struct CameraUniform {
    view_proj: mat4x4<f32>
};
@group(0) @binding(0)
var<uniform> camera: CameraUniform;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex 
fn vs_main(
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) instance_row0: vec4<f32>,
    @location(3) instance_row1: vec4<f32>,
    @location(4) instance_row2: vec4<f32>,
    @location(5) instance_row3: vec4<f32>,
    @location(6) instance_uv_offset: vec2<f32>,
    @location(7) instance_uv_scale: vec2<f32>,
    @location(8) instance_color: vec4<f32>,
    ) -> VertexOutput {
    let transform = mat4x4<f32>(instance_row0, instance_row1, instance_row2, instance_row3);
    var out: VertexOutput;
    out.clip_position = camera.view_proj * transform * vec4<f32>(position, 0.0, 1.0);
    out.uv = uv * instance_uv_scale + instance_uv_offset;
    out.color = instance_color;
    return out;
}

@group(1) @binding(0) var t_diffuse: texture_2d<f32>;
@group(1) @binding(1) var s_diffuse: sampler;

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(t_diffuse, s_diffuse, in.uv,) * in.color;
}