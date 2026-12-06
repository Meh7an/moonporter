struct Params {
    // The video's rectangle in window UV: x, y, width, height.
    rect: vec4<f32>,
    top: vec4<f32>,
    bottom: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var video_sampler: sampler;
@group(0) @binding(2) var plane_y: texture_2d<f32>;
@group(0) @binding(3) var plane_u: texture_2d<f32>;
@group(0) @binding(4) var plane_v: texture_2d<f32>;
@group(0) @binding(5) var plane_a: texture_2d<f32>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let corner = corners[index];
    var out: VertexOut;
    out.position = vec4<f32>(corner, 0.0, 1.0);
    out.uv = vec2<f32>((corner.x + 1.0) * 0.5, (1.0 - corner.y) * 0.5);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let backdrop = mix(params.top.rgb, params.bottom.rgb, in.uv.y);
    let video_uv = (in.uv - params.rect.xy) / params.rect.zw;
    if (video_uv.x < 0.0 || video_uv.x > 1.0 || video_uv.y < 0.0 || video_uv.y > 1.0) {
        return vec4<f32>(backdrop, 1.0);
    }
    // Limited-range BT.601, which is what Bink's decoder reports as MPEG range.
    let y = (textureSampleLevel(plane_y, video_sampler, video_uv, 0.0).r - 16.0 / 255.0)
        * (255.0 / 219.0);
    let u = (textureSampleLevel(plane_u, video_sampler, video_uv, 0.0).r - 128.0 / 255.0)
        * (255.0 / 224.0);
    let v = (textureSampleLevel(plane_v, video_sampler, video_uv, 0.0).r - 128.0 / 255.0)
        * (255.0 / 224.0);
    let dancer = clamp(
        vec3<f32>(y + 1.402 * v, y - 0.344136 * u - 0.714136 * v, y + 1.772 * u),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    let alpha = textureSampleLevel(plane_a, video_sampler, video_uv, 0.0).r;
    return vec4<f32>(mix(backdrop, dancer, alpha), 1.0);
}
