//! One frame of a monitor through DXGI Desktop Duplication (BGRA).
use windows::{core::{Interface, Result}, Win32::{Foundation::HMODULE, Graphics::{Direct3D::*, Direct3D11::*, Dxgi::*}}};

pub unsafe fn grab(monitor: isize) -> Result<Option<(usize, usize, Vec<u8>)>> {
    let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
    let mut a = 0;
    while let Ok(adapter) = factory.EnumAdapters1(a) {
        a += 1;
        let mut o = 0;
        while let Ok(output) = adapter.EnumOutputs(o) {
            o += 1;
            if output.GetDesc()?.Monitor.0 as isize != monitor { continue; }
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))?;
            let (Some(device), Some(context)) = (device, context) else { return Ok(None) };
            let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
            for _ in 0..5 {
                let (mut info, mut resource) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
                if duplication.AcquireNextFrame(100, &mut info, &mut resource).is_err() { continue; }
                // A frame without a present time only carries mouse movement.
                if info.LastPresentTime == 0 { duplication.ReleaseFrame()?; continue; }
                let Some(resource) = resource else { return Ok(None) };
                let texture: ID3D11Texture2D = resource.cast()?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                texture.GetDesc(&mut desc);
                desc.Usage = D3D11_USAGE_STAGING;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                let mut staging = None;
                device.CreateTexture2D(&desc, None, Some(&mut staging))?;
                let Some(staging) = staging else { return Ok(None) };
                context.CopyResource(&staging, &texture);
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                let (w, h) = (desc.Width as usize, desc.Height as usize);
                let mut pixels = Vec::with_capacity(w * h * 4);
                for y in 0..h {
                    let row = (map.pData as *const u8).add(y * map.RowPitch as usize);
                    pixels.extend_from_slice(std::slice::from_raw_parts(row, w * 4));
                }
                context.Unmap(&staging, 0);
                duplication.ReleaseFrame()?;
                return Ok(Some((w, h, pixels)));
            }
            return Ok(None);
        }
    }
    Ok(None)
}
