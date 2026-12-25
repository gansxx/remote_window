use super::{CaptureEngine, CaptureError, CaptureOutcome, CapturedFrame, ScreenCapturer};
use crate::diagnostics;
use windows::core::Interface;
use windows::Win32::Foundation::{E_ACCESSDENIED, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_INVALID_CALL, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};

pub struct DxgiCapturer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
    post_recreate_black_guard: u8,
}

struct FrameReleaseGuard(IDXGIOutputDuplication);

impl Drop for FrameReleaseGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

struct TextureUnmapGuard<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
}

impl Drop for TextureUnmapGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            self.context.Unmap(self.texture, 0);
        }
    }
}

impl DxgiCapturer {
    pub fn new() -> Result<Self, CaptureError> {
        unsafe {
            let feature_levels = [
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_10_0,
            ];
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;

            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| CaptureError::Fatal(format!("D3D11CreateDevice failed: {e}")))?;

            let device = device.ok_or_else(|| CaptureError::Fatal("missing D3D11Device".into()))?;
            let context =
                context.ok_or_else(|| CaptureError::Fatal("missing D3D11DeviceContext".into()))?;

            let dxgi_device: IDXGIDevice = device
                .cast()
                .map_err(|e| CaptureError::Fatal(format!("cast IDXGIDevice failed: {e}")))?;
            let adapter = dxgi_device
                .GetAdapter()
                .map_err(|e| CaptureError::Fatal(format!("GetAdapter failed: {e}")))?;
            let output = adapter
                .EnumOutputs(0)
                .map_err(|e| CaptureError::Fatal(format!("EnumOutputs(0) failed: {e}")))?;
            let output1: IDXGIOutput1 = output
                .cast()
                .map_err(|e| CaptureError::Fatal(format!("cast IDXGIOutput1 failed: {e}")))?;

            let duplication = output1.DuplicateOutput(&device).map_err(|e| {
                if e.code() == E_ACCESSDENIED {
                    CaptureError::AccessDenied(
                        "桌面已锁定或当前会话无抓屏权限 (E_ACCESSDENIED)".into(),
                    )
                } else {
                    CaptureError::Fatal(format!("DuplicateOutput failed: {e}"))
                }
            })?;

            let dupl_desc = duplication.GetDesc();
            let width = dupl_desc.ModeDesc.Width;
            let height = dupl_desc.ModeDesc.Height;
            if width == 0 || height == 0 {
                return Err(CaptureError::Fatal("DXGI output reported 0x0 size".into()));
            }

            Ok(Self {
                device,
                context,
                duplication,
                staging: None,
                width,
                height,
                post_recreate_black_guard: 3,
            })
        }
    }

    fn ensure_staging(&mut self, width: u32, height: u32) -> Result<&ID3D11Texture2D, CaptureError> {
        let need_new = match &self.staging {
            None => true,
            Some(_) => self.width != width || self.height != height,
        };
        if need_new {
            let desc = D3D11_TEXTURE2D_DESC {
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
            let mut tex: Option<ID3D11Texture2D> = None;
            unsafe {
                self.device
                    .CreateTexture2D(&desc, None, Some(&mut tex))
                    .map_err(|e| CaptureError::Fatal(format!("CreateTexture2D failed: {e}")))?;
            }
            self.staging = tex;
            self.width = width;
            self.height = height;
        }
        self.staging
            .as_ref()
            .ok_or_else(|| CaptureError::Fatal("staging texture missing".into()))
    }
}

impl ScreenCapturer for DxgiCapturer {
    fn capture(&mut self, timeout_ms: u32) -> Result<CaptureOutcome, CaptureError> {
        unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut desktop_resource = None;
            let res = self.duplication.AcquireNextFrame(
                timeout_ms,
                &mut frame_info,
                &mut desktop_resource,
            );

            if let Err(err) = res {
                let code = err.code();
                if code == DXGI_ERROR_WAIT_TIMEOUT {
                    return Ok(CaptureOutcome::NoChange);
                }
                if code == E_ACCESSDENIED {
                    return Err(CaptureError::AccessDenied(
                        "桌面已锁定或当前会话无抓屏权限 (E_ACCESSDENIED)".into(),
                    ));
                }
                if code == DXGI_ERROR_ACCESS_LOST || code == DXGI_ERROR_INVALID_CALL {
                    return Err(CaptureError::NeedRecreate(format!(
                        "DXGI duplication lost: {err}"
                    )));
                }
                return Err(CaptureError::Fatal(format!("AcquireNextFrame failed: {err}")));
            }

            let _release_guard = FrameReleaseGuard(self.duplication.clone());

            if frame_info.LastPresentTime == 0 || frame_info.AccumulatedFrames == 0 {
                return Ok(CaptureOutcome::NoChange);
            }

            let resource = desktop_resource
                .ok_or_else(|| CaptureError::NeedRecreate("empty desktop resource".into()))?;
            let desktop_tex: ID3D11Texture2D = resource
                .cast()
                .map_err(|e| CaptureError::Fatal(format!("cast desktop texture failed: {e}")))?;

            let mut tex_desc = D3D11_TEXTURE2D_DESC::default();
            desktop_tex.GetDesc(&mut tex_desc);
            let width = tex_desc.Width;
            let height = tex_desc.Height;
            if width == 0 || height == 0 {
                return Err(CaptureError::NeedRecreate("0x0 desktop texture".into()));
            }

            let staging = self.ensure_staging(width, height)?.clone();
            self.context.CopyResource(&staging, &desktop_tex);

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| CaptureError::Fatal(format!("Map staging texture failed: {e}")))?;
            let _unmap_guard = TextureUnmapGuard {
                context: &self.context,
                texture: &staging,
            };

            let row_bytes = (width as usize) * 4;
            let row_pitch = mapped.RowPitch as usize;
            if row_pitch < row_bytes || mapped.pData.is_null() {
                return Err(CaptureError::Fatal("invalid mapped DXGI surface pitch".into()));
            }

            let mut bgra = vec![0u8; row_bytes * (height as usize)];
            let src_ptr = mapped.pData as *const u8;
            for y in 0..(height as usize) {
                let src_row = std::slice::from_raw_parts(src_ptr.add(y * row_pitch), row_bytes);
                let dst_row = &mut bgra[y * row_bytes..(y + 1) * row_bytes];
                dst_row.copy_from_slice(src_row);
            }

            if self.post_recreate_black_guard > 0 {
                let attempt = 4 - self.post_recreate_black_guard;
                self.post_recreate_black_guard -= 1;
                if is_sampled_frame_all_black(&bgra, width, height) {
                    diagnostics::record_event(
                        "flicker",
                        "warn",
                        "black_frame_skipped",
                        "Skipped initial all-black frame after DXGI initialization/recreate",
                        serde_json::json!({
                            "attempt": attempt,
                            "width": width,
                            "height": height,
                        }),
                    );
                    return Ok(CaptureOutcome::NoChange);
                }
                self.post_recreate_black_guard = 0;
            }

            Ok(CaptureOutcome::Frame(CapturedFrame {
                width,
                height,
                bgra,
            }))
        }
    }

    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn engine(&self) -> CaptureEngine {
        CaptureEngine::Dxgi
    }
}

fn is_sampled_frame_all_black(bgra: &[u8], width: u32, height: u32) -> bool {
    if width == 0 || height == 0 || bgra.len() < (width as usize) * (height as usize) * 4 {
        return true;
    }
    let grid = 8u32;
    for gy in 0..grid {
        let y = ((gy * 2 + 1) * height) / (grid * 2);
        for gx in 0..grid {
            let x = ((gx * 2 + 1) * width) / (grid * 2);
            let idx = ((y * width + x) * 4) as usize;
            if bgra[idx] != 0 || bgra[idx + 1] != 0 || bgra[idx + 2] != 0 {
                return false;
            }
        }
    }
    true
}
