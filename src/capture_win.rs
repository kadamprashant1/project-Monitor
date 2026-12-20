//! Windows primary-monitor capture via DXGI Desktop Duplication.
//!
//! This is intentionally a *primary output* implementation behind
//! [`CapturedFrame`]/[`crate::media::CaptureSource`]. It copies raw BGRA frames
//! to CPU because Stage 4's OpenH264 software path needs I420; the zero-copy
//! D3D11 -> NV12 -> hardware MFT path is NOT IMPLEMENTED here.
//!
//! `new()` also returns the desktop output's size and position; a future
//! virtual-display capture replaces output selection with the VDD monitor's
//! device path.

use crate::media::{CaptureSource, CapturedFrame};
use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::Interface;

pub struct PrimaryMonitorCapture {
    // Kept alive for the lifetime of the duplication/context objects.
    _device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    width: u32,
    height: u32,
}

impl PrimaryMonitorCapture {
    /// Create a Desktop Duplication session on the first output that accepts one.
    /// The D3D11 device must be created on the same adapter as the output.
    pub fn new() -> Result<Self> {
        unsafe {
            // COM is required by DXGI/D3D11. Safe to call once per media thread.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

            let factory: IDXGIFactory1 = CreateDXGIFactory1().context("CreateDXGIFactory1")?;

            for adapter_index in 0.. {
                let adapter = match factory.EnumAdapters1(adapter_index) {
                    Ok(a) => a,
                    Err(_) => break,
                };

                let mut device_out: Option<ID3D11Device> = None;
                let mut context_out: Option<ID3D11DeviceContext> = None;
                let create = D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device_out),
                    None,
                    Some(&mut context_out),
                );
                let (Some(device), Some(context)) = (device_out, context_out) else {
                    if let Err(e) = create {
                        tracing::debug!("D3D11 device on adapter {adapter_index} failed: {e}");
                    }
                    continue;
                };
                if let Err(e) = create {
                    tracing::debug!("D3D11CreateDevice warning on adapter {adapter_index}: {e}");
                }

                for output_index in 0.. {
                    let output: IDXGIOutput = match adapter.EnumOutputs(output_index) {
                        Ok(o) => o,
                        Err(_) => break,
                    };
                    let output1: IDXGIOutput1 = match output.cast() {
                        Ok(o) => o,
                        Err(_) => continue,
                    };
                    let duplication = match output1.DuplicateOutput(&device) {
                        Ok(d) => d,
                        Err(e) => {
                            tracing::debug!(
                                "DuplicateOutput failed on adapter {adapter_index} output {output_index}: {e}"
                            );
                            continue;
                        }
                    };

                    let desc = duplication.GetDesc();
                    let width = desc.ModeDesc.Width;
                    let height = desc.ModeDesc.Height;
                    if width == 0 || height == 0 {
                        continue;
                    }

                    let staging_desc = D3D11_TEXTURE2D_DESC {
                        Width: width,
                        Height: height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    };
                    let mut staging_out: Option<ID3D11Texture2D> = None;
                    device
                        .CreateTexture2D(&staging_desc, None, Some(&mut staging_out))
                        .context("CreateTexture2D(staging)")?;
                    let staging = staging_out.ok_or_else(|| anyhow!("no staging texture"))?;

                    tracing::info!(
                        "DXGI Desktop Duplication: adapter {adapter_index}, output {output_index}, {width}x{height}"
                    );
                    return Ok(Self {
                        _device: device,
                        context,
                        duplication,
                        staging,
                        width,
                        height,
                    });
                }
                let _ = &device;
            }
            Err(anyhow!(
                "no DXGI output accepted Desktop Duplication (try --test-pattern)"
            ))
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

impl CaptureSource for PrimaryMonitorCapture {
    fn name(&self) -> &'static str {
        "dxgi-desktop-duplication-primary"
    }

    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;

            match self
                .duplication
                .AcquireNextFrame(timeout_ms, &mut info, &mut resource)
            {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                    // Mode change, UAC secure desktop, lock, or GPU reset.
                    // Starter: report the loss; the pipeline stops and the
                    // client reconnects. TODO: rebuild duplication in place.
                    return Err(anyhow!("DXGI_ERROR_ACCESS_LOST: {e}"));
                }
                Err(e) => return Err(anyhow!("AcquireNextFrame: {e}")),
            }

            // A frame with no new desktop present is usually pointer-only.
            // Cursor is handled by the separate cursor channel in the design;
            // Stage 4 does not implement cursor metadata, so skip it.
            if info.LastPresentTime == 0 {
                let _ = self.duplication.ReleaseFrame();
                return Ok(None);
            }

            let result = (|| -> Result<Option<CapturedFrame>> {
                let resource =
                    resource.ok_or_else(|| anyhow!("AcquireNextFrame returned no resource"))?;
                let texture: ID3D11Texture2D = resource.cast().context("cast ID3D11Texture2D")?;

                // Copy to a staging texture so the duplication surface can be
                // released promptly; then map and copy rows to a tight BGRA Vec.
                self.context.CopyResource(&self.staging, &texture);
                let mut mapped =
                    windows::Win32::Graphics::Direct3D11::D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .context("Map staging texture")?;
                if mapped.pData.is_null() {
                    self.context.Unmap(&self.staging, 0);
                    return Err(anyhow!("Map returned null pointer"));
                }
                let row_bytes = (self.width as usize) * 4;
                let row_pitch = mapped.RowPitch as usize;
                let src = std::slice::from_raw_parts(
                    mapped.pData as *const u8,
                    row_pitch.saturating_mul(self.height as usize),
                );
                let mut bgra = vec![0u8; row_bytes * self.height as usize];
                for row in 0..self.height as usize {
                    let s = row * row_pitch;
                    let d = row * row_bytes;
                    bgra[d..d + row_bytes].copy_from_slice(&src[s..s + row_bytes]);
                }
                self.context.Unmap(&self.staging, 0);

                Ok(Some(CapturedFrame {
                    width: self.width,
                    height: self.height,
                    bgra,
                }))
            })();

            let _ = self.duplication.ReleaseFrame();
            result
        }
    }
}
