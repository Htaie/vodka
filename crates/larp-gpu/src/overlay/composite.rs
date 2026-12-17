//! Composite F9 straight from its existing upload. A root SRV needs no
//! shader-visible descriptor or texture copy. Encode the pixels exactly
//! as for the opaque path so HDR paper white and the fallback stay in sync.

use std::sync::OnceLock;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use super::Texel;

const SOURCE: &str = r#"
ByteAddressBuffer image : register(t0);
cbuffer Params : register(b0) {
    uint2 origin;
    uint2 extent;
    uint pitch;
    uint encoding;
    float radius;
};

float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4 - 1, 1 - float(i >> 1) * 4, 0, 1);
}

float4 pixel(float4 pos : SV_Position) : SV_Target {
    uint2 p = uint2(pos.xy) - origin;
    if (any(p >= extent)) return 0;
    uint start = p.y * pitch;
    float3 c;
    if (encoding == 3) {
        uint2 v = image.Load2(start + p.x * 8);
        c = f16tof32(uint3(v.x, v.x >> 16, v.y) & 65535);
    } else {
        uint v = image.Load(start + p.x * 4);
        if (encoding == 2) {
            c = float3(uint3(v, v >> 10, v >> 20) & 1023) / 1023.0;
        } else {
            c = float3(uint3(v, v >> 8, v >> 16) & 255) / 255.0;
            if (encoding == 1) c = c.bgr;
        }
    }
    // Distance to a rounded rectangle. A subtle one-pixel highlight
    // separates the edge from dark scenes. Keep bright glyphs opaque.
    float2 edge = min(float2(p) + 0.5, float2(extent - p) - 0.5);
    float d = radius - length(max(radius - edge, 0));
    float opacity = lerp(0.82, 1.0, smoothstep(0.22, 0.50, max(c.r, max(c.g, c.b))));
    return float4(c + 0.10 * saturate(1.5 - d), opacity * saturate(d + 0.5));
}
"#;

pub(super) struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    encoding: u32,
}

impl Pass {
    /// Created once on the same worker that prepares F9. One back-buffer
    /// format per supported texel layout, with a cached opaque fallback.
    pub(super) fn for_format(device: &ID3D12Device, format: DXGI_FORMAT, texel: Texel) -> Option<&'static Self> {
        static CACHE: [OnceLock<Option<Pass>>; 4] = [const { OnceLock::new() }; 4];
        let encoding = match texel {
            Texel::Rgba8 => 0,
            Texel::Bgra8 => 1,
            Texel::Rgb10a2 => 2,
            Texel::Rgba16f => 3,
        };
        CACHE[encoding as usize]
            .get_or_init(|| {
                Self::new(device, format, encoding)
                    .map_err(|e| {
                        tracing::warn!(error = %e, "F9: blending unavailable, using opaque panel");
                    })
                    .ok()
            })
            .as_ref()
    }

    fn new(device: &ID3D12Device, format: DXGI_FORMAT, encoding: u32) -> windows::core::Result<Self> {
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("pixel"), s!("ps_5_1"))?;
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR::default(),
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        Num32BitValues: 7,
                        ..Default::default()
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            ..Default::default()
        };
        // SAFETY: the parameters and serialized root bytes outlive the calls.
        let root: ID3D12RootSignature = unsafe {
            let mut blob: Option<ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
            device.CreateRootSignature(0, bytes)?
        };
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
            pShaderBytecode: bytes.as_ptr().cast(),
            BytecodeLength: bytes.len(),
        };
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_SRC_ALPHA,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
        formats[0] = format;
        // SAFETY: shader bytecode and borrowed root live through PSO creation.
        let pipeline = unsafe {
            device.CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs),
                PS: code(&ps),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: formats,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            })?
        };
        Ok(Self {
            root,
            pipeline,
            encoding,
        })
    }

    /// The layer's own present list. Both present paths expect the same
    /// back-buffer state on entry and exit, including when F10 is open.
    pub(super) fn record(
        &self,
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        buffer: &ID3D12Resource,
        [x, y, w, h]: [u32; 4],
        pitch: u32,
    ) {
        use crate::host::transition;
        let target = host.rtv(0, Some(back), None);
        let radius = (w as f32 / 30.0).min(h as f32 / 2.0);
        let constants = [x, y, w, h, pitch, self.encoding, radius.to_bits()];
        let dest = D3D12_RESOURCE_STATE_COPY_DEST;
        let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
        // SAFETY: the caller checked the viewport fits the back buffer and
        // retains the GENERIC_READ upload until this list finishes. Root
        // and pipeline are cached for the lifetime of the host device.
        unsafe {
            list.ResourceBarrier(&[transition(back, dest, rt)]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(&self.pipeline);
            list.SetGraphicsRootShaderResourceView(0, buffer.GetGPUVirtualAddress());
            list.SetGraphicsRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
            list.OMSetRenderTargets(1, Some(&target), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: x as f32,
                TopLeftY: y as f32,
                Width: w as f32,
                Height: h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[RECT {
                left: x as i32,
                top: y as i32,
                right: (x + w) as i32,
                bottom: (y + h) as i32,
            }]);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            list.DrawInstanced(3, 1, 0, 0);
            list.ResourceBarrier(&[transition(back, rt, dest)]);
        }
    }
}

#[cfg(test)]
#[test]
fn composite_shaders_compile_without_a_device() {
    crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1")).unwrap();
    crate::host::compile(SOURCE, s!("pixel"), s!("ps_5_1")).unwrap();
}
