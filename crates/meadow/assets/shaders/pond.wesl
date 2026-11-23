// The pond's colour, from `PondMaterial` in `crates/meadow/src/lib.rs`. A shader file of
// the game's own, loaded from disk, so driven runs show they draw it (#80).
import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> color: vec4<f32>;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    return color;
}
