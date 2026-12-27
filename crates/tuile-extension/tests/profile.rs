// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The shader profile, item by item: what it takes, and each thing it
//! refuses, by the rule.

use tuile_extension::check::check;
use tuile_extension::{
    Manifest, PassDecl, TextureDecl, TextureFormat, TextureSize, UniformField, Version, Wrap,
};

const LAYER: &[UniformField] = &[UniformField::scalar("base"), UniformField::vec4("shape")];

fn noise(name: &'static str) -> TextureDecl {
    TextureDecl {
        name: name.into(),
        size: TextureSize::D3([32; 3]),
        format: TextureFormat::Rgba8Unorm,
        levels: 6,
        wrap: Wrap::Repeat,
    }
}

fn pass(wgsl: &str) -> Manifest {
    Manifest {
        id: "example.mist".into(),
        version: Version(1, 0, 0),
        prefix: "mist".into(),
        params: (&[][..]).into(),
        geometry: false,
        pass: Some(PassDecl {
            wgsl: wgsl.to_owned().into(),
            function: "mist_over".into(),
            distance: true,
            uniform: vec![
                UniformField::position("anchor"),
                UniformField::count("layers"),
                UniformField::records("layer", LAYER, 4),
            ]
            .into(),
            textures: vec![noise("shape"), noise("grain")].into(),
        }),
        scales: false,
    }
}

/// A body for the function called, among what else the source has.
fn with(items: &str, body: &str) -> Manifest {
    pass(&format!(
        "{items}\nfn mist_over(coord: vec2u, ray: vec3f, distance: f32) -> vec4f {{\n{body}\n}}\n"
    ))
}

/// A pass that uses all the profile has: a loop, a struct and constants of
/// its own, every kind of uniform field, a texture, every helper.
#[test]
fn a_pass_within_the_profile_is_taken() {
    let taken = with(
        "const mist_STEPS: u32 = 8u;\n         struct mist_Seen { light: vec3f, through: f32 }\n         fn mist_density(p: vec3f, i: u32) -> f32 {\n             let layer = mist_uniform.layer[i];\n             let at = (p - mist_uniform.anchor) * layer.shape.xyz;\n             let noise = textureSampleLevel(mist_shape, mist_shape_sampler, at, 1.0).r;\n             return noise * step(layer.base, tuile_height(p));\n         }",
        "var seen = mist_Seen(vec3f(0.0), 1.0);\n         let span = min(distance, 1000.0);\n         for (var i = 0u; i < mist_STEPS; i++) {\n             let at = span * (f32(i) + tuile_hash(coord, i)) / f32(mist_STEPS);\n             if (at > TUILE_FAR) { break; }\n             seen.through *= exp(-mist_density(ray * at, i % max(mist_uniform.layers, 1u)));\n         }\n         seen.light = (1.0 - seen.through) * (tuile_frame.sun + tuile_frame.sky);\n         return vec4f(seen.light, 1.0 - seen.through);",
    );
    assert_eq!(check(&taken), Ok(()));
}

#[test]
fn what_the_profile_has_not_is_refused_by_the_rule() {
    let nothing = "return vec4f(0.0);";
    let sampled = |how: &str| format!("return {how};");
    let cases = [
        (
            "@fragment fn mist_main() -> @location(0) vec4f { return vec4f(); }",
            nothing,
            "entry point",
        ),
        ("var<private> mist_seen: f32;", nothing, "global variable"),
        (
            "@group(2) @binding(7) var mist_other: texture_2d<f32>;",
            nothing,
            "global variable",
        ),
        ("var<workgroup> mist_all: f32;", nothing, "global variable"),
        ("fn density() -> f32 { return 0.0; }", nothing, "prefix"),
        ("const STEPS: u32 = 8u;", nothing, "prefix"),
        (
            "struct Seen { a: f32 }\nfn mist_of(s: Seen) -> f32 { return s.a; }",
            nothing,
            "prefix",
        ),
        ("", "return vec4f(dpdx(ray.x));", "derivative"),
        (
            "",
            "if (ray.x > 0.0) { return vec4f(fwidth(ray.x)); } return vec4f();",
            "derivative",
        ),
        (
            "",
            &sampled("textureSample(mist_shape, mist_shape_sampler, ray)"),
            "textureSampleLevel",
        ),
        (
            "",
            &sampled("textureSampleLevel(mist_shape, mist_grain_sampler, ray, 0.0)"),
            "not its own",
        ),
        (
            "",
            "loop { if (ray.x > 0.0) { discard; } break; }\nreturn vec4f();",
            "discard",
        ),
        ("", "workgroupBarrier(); return vec4f();", "barrier"),
        ("", "return vec4f(f32(1.0lf));", "64"),
        ("", "return vec4f(nowhere);", "line 3"),
        (
            "",
            "tuile_frame.sun = vec3f(1.0); return vec4f();",
            "only read",
        ),
        (
            "",
            "let f = &tuile_frame; (*f).shown_s = 0.0; return vec4f();",
            "only read",
        ),
    ];
    for (items, body, said) in cases {
        let why = check(&with(items, body)).expect_err(body).0;
        assert!(why.contains("example.mist"), "{why}");
        assert!(why.contains(said), "`{items}` `{body}`: {why}");
    }
}

/// The function is the one declared, with the arguments it says.
#[test]
fn a_function_of_another_shape_is_refused() {
    for source in [
        "fn mist_other(coord: vec2u, ray: vec3f, distance: f32) -> vec4f { return vec4f(); }",
        "fn mist_over(coord: vec2u, ray: vec3f, distance: u32) -> vec4f { return vec4f(); }",
        "fn mist_over(coord: vec2u, ray: vec3f, distance: f32) -> vec3f { return vec3f(); }",
    ] {
        assert!(check(&pass(source)).is_err(), "{source}");
    }
}
