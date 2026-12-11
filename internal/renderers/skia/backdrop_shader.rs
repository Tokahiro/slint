// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

use std::cell::RefCell;
use std::collections::HashMap;

use skia_safe::runtime_effect::{ChildType, RuntimeShaderBuilder, uniform};
use skia_safe::{ImageFilter, Rect, RuntimeEffect, TileMode, image_filters};

/// The uniforms a backdrop shader may declare, as (name, type, declaration).
const UNIFORMS: [(&str, uniform::Type, &str); 7] = [
    ("size", uniform::Type::Float2, "uniform float2 size"),
    ("radii", uniform::Type::Float4, "uniform float4 radii"),
    ("scale", uniform::Type::Float, "uniform float scale"),
    ("params", uniform::Type::Float4, "uniform float4 params"),
    ("params2", uniform::Type::Float4, "uniform float4 params2"),
    ("sharp", uniform::Type::Float2, "uniform float2 sharp"),
    ("wide", uniform::Type::Float2, "uniform float2 wide"),
];

thread_local! {
    // `None` for a name drawn before anything was registered under it, so it's logged once.
    static SHADERS: RefCell<HashMap<String, Option<RuntimeEffect>>> = RefCell::default();
}

/// Registers `sksl` as the backdrop shader `name`, which a `Rectangle` with
/// `backdrop-shader: "name"` draws its backdrop through.
/// Call it on the thread that renders, before the first frame that draws it.
/// It replaces a shader registered under the same name.
///
/// `sksl` is a Skia shader whose `main` receives a point in the rectangle's physical pixels,
/// from its top left corner.
/// It declares `uniform shader backdrop`, which holds the backdrop blurred by `backdrop-blur`,
/// and may declare any of these uniforms:
///
/// - `uniform float2 size`: the rectangle's size in physical pixels.
/// - `uniform float4 radii`: its corner radii in physical pixels, as Skia draws them,
///   top left, top right, bottom right, bottom left.
/// - `uniform float scale`: physical pixels per logical pixel.
/// - `uniform float4 params`: `backdrop-param-1` to `backdrop-param-4`.
/// - `uniform float4 params2`: `backdrop-param-5` to `backdrop-param-8`.
/// - `uniform float2 sharp`: `backdrop` holds the unblurred backdrop too, at `p + sharp`.
/// - `uniform float2 wide`: `backdrop` holds the backdrop blurred by `backdrop-wide-blur` too,
///   at `p + wide`.
///
/// The shader may read each copy up to `backdrop-reach` away from the point.
/// Each copy beyond the first costs another layer the size of the rectangle and its reach.
/// Returns Skia's compiler error, or the declaration that breaks this contract.
pub fn register_backdrop_shader(name: &str, sksl: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("a backdrop shader needs a name".into());
    }
    let effect = RuntimeEffect::make_for_shader(sksl, None)?;
    match effect.children() {
        [child] if child.name() == "backdrop" && child.ty() == ChildType::Shader => {}
        _ => return Err("declare one child, 'uniform shader backdrop'".into()),
    }
    for declared in effect.uniforms() {
        match UNIFORMS.iter().find(|(name, ..)| *name == declared.name()) {
            Some((_, ty, _))
                if declared.ty() == *ty && !declared.flags().contains(uniform::Flags::ARRAY) => {}
            Some((.., declaration)) => return Err(format!("declare it as '{declaration}'")),
            None => return Err(format!("'{}' isn't a backdrop shader uniform", declared.name())),
        }
    }
    SHADERS.with_borrow_mut(|shaders| shaders.insert(name.into(), Some(effect)));
    Ok(())
}

/// What a backdrop shader reads for one rectangle, see [`register_backdrop_shader`].
pub struct Uniforms {
    pub size: [f32; 2],
    pub radii: [f32; 4],
    pub scale: f32,
    pub params: [f32; 8],
}

/// A Gaussian blur of the backdrop, or `None` for the backdrop itself.
pub fn blur(sigma: f32) -> Option<ImageFilter> {
    if sigma > 0. { image_filters::blur((sigma, sigma), None, None, None) } else { None }
}

/// The shader `name` over `blurred`, the blurred backdrop, or the backdrop itself where it's
/// `None`, and over the backdrop blurred by `wide_sigma` where it reads that, reading each up
/// to `reach` physical pixels away.
/// `None` where nothing is registered as `name` or Skia can't make the filter.
pub fn filter(
    name: &str,
    blurred: Option<ImageFilter>,
    wide_sigma: f32,
    uniforms: &Uniforms,
    reach: f32,
) -> Option<ImageFilter> {
    let effect = SHADERS.with_borrow_mut(|shaders| {
        if let Some(effect) = shaders.get(name) {
            return effect.clone();
        }
        i_slint_core::debug_log!("Skia renderer: no backdrop shader is registered as '{name}'");
        shaders.insert(name.into(), None);
        None
    })?;
    let declares = |uniform: &str| effect.find_uniform(uniform).is_some();
    let mut builder = RuntimeShaderBuilder::new(effect.clone());
    let (params, params2) = uniforms.params.split_at(4);
    let values: [(&str, &[f32]); 5] = [
        ("size", &uniforms.size),
        ("radii", &uniforms.radii),
        ("scale", core::slice::from_ref(&uniforms.scale)),
        ("params", params),
        ("params2", params2),
    ];
    for (uniform, value) in values {
        if declares(uniform) {
            builder.set_uniform_float(uniform, value).ok()?;
        }
    }
    let more: Vec<_> = [("sharp", None), ("wide", blur(wide_sigma))]
        .into_iter()
        .filter(|(uniform, _)| declares(uniform))
        .collect();
    if more.is_empty() {
        return image_filters::runtime_shader_with_options(
            &builder, reach, "backdrop", blurred, false,
        );
    }
    // Skia's runtime shader filter takes one input, so the copies lie side by side in it.
    let read = Rect::from_wh(uniforms.size[0], uniforms.size[1]).with_outset((reach, reach));
    let step = (read.width() + 1.).ceil();
    let crop = |input| image_filters::crop(read, TileMode::Decal, input);
    let mut copies = vec![Some(crop(blurred)?)];
    let mut offset = 0.;
    for (uniform, input) in more {
        offset += step;
        builder.set_uniform_float(uniform, &[offset, 0.]).ok()?;
        copies.push(Some(image_filters::offset((offset, 0.), crop(input)?, None)?));
    }
    image_filters::runtime_shader_with_options(
        &builder,
        offset + reach,
        "backdrop",
        image_filters::merge(copies, None),
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use skia_safe::{Color, Paint, canvas::SaveLayerRec, surfaces};

    const SQUARE: Uniforms =
        Uniforms { size: [10., 10.], radii: [0.; 4], scale: 1., params: [0.; 8] };

    #[test]
    fn a_shader_that_keeps_the_contract_draws() {
        let sksl = "uniform shader backdrop; uniform float4 params; uniform float scale;
            half4 main(float2 p) { return backdrop.eval(p + params.xy * scale); }";
        register_backdrop_shader("kept", sksl).unwrap();
        assert!(filter("kept", None, 0., &SQUARE, 4.).is_some());
    }

    #[test]
    fn a_name_nothing_is_registered_as_draws_no_shader() {
        assert!(filter("unknown", None, 0., &SQUARE, 0.).is_none());
    }

    #[test]
    fn a_shader_that_breaks_the_contract_is_refused() {
        let refused = |sksl| register_backdrop_shader("refused", sksl).unwrap_err();
        assert_eq!(
            refused("half4 main(float2 p) { return half4(1); }"),
            "declare one child, 'uniform shader backdrop'"
        );
        assert_eq!(
            refused(
                "uniform shader backdrop; uniform float size;
                half4 main(float2 p) { return backdrop.eval(p) * size; }"
            ),
            "declare it as 'uniform float2 size'"
        );
        assert_eq!(
            refused(
                "uniform shader backdrop; uniform float strength;
                half4 main(float2 p) { return backdrop.eval(p) * strength; }"
            ),
            "'strength' isn't a backdrop shader uniform"
        );
        assert!(refused("half4 main(float2 p) {").contains("error"));
        assert!(filter("refused", None, 0., &SQUARE, 0.).is_none());
    }

    #[test]
    fn the_sharp_and_the_wide_copy_lie_where_the_shader_reads_them() {
        // Rows 0 to 6 show the sharp copy, 7 to 13 the blurred one and 14 to 19 the wide one.
        let sksl = "uniform shader backdrop; uniform float2 sharp; uniform float2 wide;
            half4 main(float2 p) {
                return p.y < 7 ? backdrop.eval(p + sharp)
                    : p.y < 14 ? backdrop.eval(p) : backdrop.eval(p + wide);
            }";
        register_backdrop_shader("rows", sksl).unwrap();
        let uniforms = Uniforms { size: [40., 20.], ..SQUARE };
        let filter = filter("rows", blur(2.), 6., &uniforms, 0.).unwrap();

        // A red left half beside a blue right half, behind the rectangle.
        let mut surface = surfaces::raster_n32_premul((40, 20)).unwrap();
        let canvas = surface.canvas();
        canvas.clear(Color::BLUE);
        canvas.draw_rect(Rect::from_wh(20., 20.), Paint::default().set_color(Color::RED));
        let bounds = Rect::from_wh(40., 20.);
        canvas.save_layer(&SaveLayerRec::default().bounds(&bounds).backdrop(&filter));
        canvas.restore();
        let image = surface.image_snapshot();
        let pixels = image.peek_pixels().unwrap();
        let blue = |x, y| pixels.get_color((x, y)).b();

        assert_eq!(pixels.get_color((19, 3)), Color::RED);
        assert_eq!(pixels.get_color((20, 3)), Color::BLUE);
        assert!(blue(19, 10) > 50, "the blurred copy mixes red and blue at the edge");
        assert!(blue(14, 10) < 10, "and is red a few pixels away");
        assert!(blue(14, 17) > 25, "where the wide copy still mixes them");
    }
}
