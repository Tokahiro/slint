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

/// Flags of a uniform that change what the shader receives: an array, a color that Skia converts
/// to the surface's color space, or half precision, which a GPU may store too coarsely for the
/// offsets of `sharp` and `wide`.
const ALTERED: uniform::Flags =
    uniform::Flags::ARRAY.union(uniform::Flags::COLOR).union(uniform::Flags::HALF_PRECISION);

thread_local! {
    static SHADERS: RefCell<HashMap<String, RuntimeEffect>> = RefCell::default();
    static LAST_UNKNOWN_NAME: RefCell<String> = RefCell::default();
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
/// The copies lie side by side in one layer, so each copy beyond the first widens it
/// by the rectangle's width and twice its reach.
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
            Some((_, ty, _)) if declared.ty() == *ty && !declared.flags().intersects(ALTERED) => {}
            Some((.., declaration)) => return Err(format!("declare it as '{declaration}'")),
            None => return Err(format!("'{}' isn't a backdrop shader uniform", declared.name())),
        }
    }
    SHADERS.with_borrow_mut(|shaders| shaders.insert(name.into(), effect));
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
    let Some(effect) = SHADERS.with_borrow(|shaders| shaders.get(name).cloned()) else {
        LAST_UNKNOWN_NAME.with_borrow_mut(|last| {
            if last != name {
                i_slint_core::debug_log!(
                    "Skia renderer: no backdrop shader is registered as '{name}'"
                );
                name.clone_into(last);
            }
        });
        return None;
    };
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
    use skia_safe::{Color, Paint, Pixmap, canvas::SaveLayerRec, surfaces};

    const SQUARE: Uniforms =
        Uniforms { size: [10., 10.], radii: [0.; 4], scale: 1., params: [0.; 8] };

    /// Draws `filter` over a 40×20 rectangle 10 pixels from the left of a 60×20 backdrop,
    /// red up to the rectangle's middle and blue past it, and calls `check` on the result.
    fn draw(filter: &ImageFilter, check: impl FnOnce(&Pixmap)) {
        let mut surface = surfaces::raster_n32_premul((60, 20)).unwrap();
        let canvas = surface.canvas();
        canvas.clear(Color::BLUE);
        canvas.draw_rect(Rect::from_wh(30., 20.), Paint::default().set_color(Color::RED));
        canvas.translate((10., 0.));
        let bounds = Rect::from_wh(40., 20.);
        canvas.save_layer(&SaveLayerRec::default().bounds(&bounds).backdrop(filter));
        canvas.restore();
        let image = surface.image_snapshot();
        check(&image.peek_pixels().unwrap());
    }

    #[test]
    fn a_shader_that_keeps_the_contract_draws() {
        let sksl = "uniform shader backdrop; uniform float4 params; uniform float scale;
            half4 main(float2 p) { return backdrop.eval(p + params.xy * scale); }";
        register_backdrop_shader("kept", sksl).unwrap();
        assert!(filter("kept", None, 0., &SQUARE, 4.).is_some());
    }

    #[test]
    fn the_uniforms_carry_the_rectangle_and_its_params() {
        let sksl = "uniform shader backdrop; uniform float2 size; uniform float4 radii;
            uniform float scale; uniform float4 params; uniform float4 params2;
            half4 main(float2 p) {
                return half4(params.x, params2.w * scale, radii.z / size.x, 1);
            }";
        register_backdrop_shader("uniforms", sksl).unwrap();
        let uniforms = Uniforms {
            size: [40., 20.],
            radii: [1., 2., 16., 3.],
            scale: 2.,
            params: [0.2, 0., 0., 0., 0., 0., 0., 0.3],
        };
        let filter = filter("uniforms", None, 0., &uniforms, 0.).unwrap();
        draw(&filter, |pixels| {
            assert_eq!(pixels.get_color((30, 10)), Color::from_rgb(51, 153, 102));
        });
    }

    #[test]
    fn a_name_nothing_is_registered_as_draws_no_shader() {
        assert!(filter("unknown", None, 0., &SQUARE, 0.).is_none());
    }

    #[test]
    fn a_shader_that_breaks_the_contract_is_refused() {
        let refused = |sksl: &str| register_backdrop_shader("refused", sksl).unwrap_err();
        assert_eq!(
            refused("half4 main(float2 p) { return half4(1); }"),
            "declare one child, 'uniform shader backdrop'"
        );
        for declaration in
            ["uniform float size", "uniform half2 size", "layout(color) uniform float4 size"]
        {
            assert_eq!(
                refused(&format!(
                    "uniform shader backdrop; {declaration};
                    half4 main(float2 p) {{ return backdrop.eval(p) * half(size.x); }}"
                )),
                "declare it as 'uniform float2 size'",
                "{declaration}"
            );
        }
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
        let sksl = "uniform shader backdrop; uniform float2 sharp; uniform float2 wide;
            half4 main(float2 p) {
                return p.y < 7 ? backdrop.eval(p + sharp)
                    : p.y < 14 ? backdrop.eval(p) : backdrop.eval(p + wide);
            }";
        register_backdrop_shader("rows", sksl).unwrap();
        let uniforms = Uniforms { size: [40., 20.], ..SQUARE };
        let filter = filter("rows", blur(2.), 6., &uniforms, 0.).unwrap();
        draw(&filter, |pixels| {
            let blue = |x, y| pixels.get_color((x, y)).b();
            assert_eq!(pixels.get_color((29, 3)), Color::RED);
            assert_eq!(pixels.get_color((30, 3)), Color::BLUE);
            assert!(blue(29, 10) > 50, "the blurred copy mixes red and blue at the edge");
            assert!(blue(24, 10) < 10, "and is red a few pixels away");
            assert!(blue(24, 17) > 25, "where the wide copy still mixes them");
        });
    }

    #[test]
    fn each_copy_holds_the_backdrop_up_to_reach_past_the_rectangle() {
        let sksl = "uniform shader backdrop; uniform float2 sharp; uniform float2 wide;
            half4 main(float2 p) {
                float2 q = p + float2(p.x < 20 ? -4 : 4, 0);
                return p.y < 7 ? backdrop.eval(q + sharp)
                    : p.y < 14 ? backdrop.eval(q) : backdrop.eval(q + wide);
            }";
        register_backdrop_shader("reach", sksl).unwrap();
        let uniforms = Uniforms { size: [40., 20.], ..SQUARE };
        let filter = filter("reach", blur(1.), 1., &uniforms, 4.).unwrap();
        draw(&filter, |pixels| {
            for y in [3, 10, 17] {
                assert!(pixels.get_color((10, y)).r() > 200, "row {y} reads red left of it");
                assert!(pixels.get_color((49, y)).b() > 200, "row {y} reads blue right of it");
            }
        });
    }
}
