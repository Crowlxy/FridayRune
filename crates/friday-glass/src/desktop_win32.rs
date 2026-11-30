//! Windows Desktop Duplication for the Liquid Glass backdrop.
//!
//! Friday's window must set `WDA_EXCLUDEFROMCAPTURE`. The monitor snapshot stays
//! on the GPU, and only the window crop is read back into transient CPU memory.

use std::slice;

use windows::{
    Win32::{
        Foundation::E_ACCESSDENIED,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
                D3D11_MAPPED_SUBRESOURCE, D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION, D3D11_SDK_VERSION,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
                    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_IDENTITY,
                    DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180,
                    DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_UNSPECIFIED,
                },
                CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED,
                DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, DXGI_ERROR_NOT_FOUND,
                DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT,
                DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTPUT_DESC, IDXGIAdapter1, IDXGIFactory1,
                IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication,
            },
            Gdi::{DEVMODEW, DM_POSITION, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsExW},
        },
    },
    core::{Error, Interface, PCWSTR},
};

use crate::backdrop::{BackdropFrame, ScreenRect};

pub struct DxgiDesktopCapturer {
    output_name: String,
    inventory: Option<OutputInventory>,
    session: Option<CaptureSession>,
    revision: u64,
}

impl Default for DxgiDesktopCapturer {
    fn default() -> Self {
        Self::new()
    }
}

impl DxgiDesktopCapturer {
    pub fn new() -> Self {
        Self {
            output_name: String::from("Uninitialized"),
            inventory: None,
            session: None,
            revision: 0,
        }
    }

    pub fn active_output_name(&self) -> &str {
        &self.output_name
    }

    pub fn pause(&mut self) {
        self.session = None;
        self.inventory = None;
        self.output_name.clear();
        self.output_name.push_str("Uninitialized");
    }

    pub fn capture_region(&mut self, rect: ScreenRect) -> Result<Option<BackdropFrame>, String> {
        if rect.width == 0 || rect.height == 0 {
            return Err("Desktop capture requires a nonempty window rectangle".to_owned());
        }

        match self.capture_crop(rect) {
            Ok(Some(rgba)) => {
                self.revision += 1;
                Ok(Some(BackdropFrame {
                    width: rect.width,
                    height: rect.height,
                    rgba,
                    revision: self.revision,
                }))
            }
            Ok(None) => Ok(None),
            Err(reason) => {
                self.pause();
                Err(reason)
            }
        }
    }

    fn capture_crop(&mut self, rect: ScreenRect) -> Result<Option<Vec<u8>>, String> {
        let refresh = self.inventory.as_ref().is_none_or(|inventory| {
            // SAFETY: The retained factory is valid and IsCurrent takes no pointers.
            let current = unsafe { inventory.factory.IsCurrent() };
            !current.as_bool()
        });
        if refresh {
            self.pause();
            self.inventory = Some(OutputInventory::enumerate()?);
        }

        let inventory = self.inventory.as_ref().expect("DXGI inventory initialized");
        let (index, crop) =
            select_output(rect, inventory.outputs.iter().map(|output| output.bounds))
                .ok_or("Window does not intersect an attached desktop output")?;
        let output = &inventory.outputs[index];
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.output_index != index)
        {
            // Release the previous duplication before opening another output.
            self.session = None;
            self.session = Some(CaptureSession::open(index, output)?);
            self.output_name.clone_from(&output.name);
        }

        self.session
            .as_mut()
            .expect("DXGI session initialized")
            .capture(rect, crop)
    }
}

struct OutputInventory {
    factory: IDXGIFactory1,
    outputs: Vec<Output>,
}

struct Output {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput,
    bounds: ScreenRect,
    name: String,
}

impl OutputInventory {
    fn enumerate() -> Result<Self, String> {
        // SAFETY: The requested interface is a valid DXGI factory interface.
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }
            .map_err(|e| dxgi_error("CreateDXGIFactory1", e))?;
        let mut outputs = Vec::new();
        for adapter_index in 0.. {
            // SAFETY: The factory is live and an out-of-range index returns NOT_FOUND.
            let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
                Ok(adapter) => adapter,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(dxgi_error("EnumAdapters1", e)),
            };
            for output_index in 0.. {
                // SAFETY: The adapter is live and an out-of-range index returns NOT_FOUND.
                let output = match unsafe { adapter.EnumOutputs(output_index) } {
                    Ok(output) => output,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(e) => return Err(dxgi_error("EnumOutputs", e)),
                };
                // SAFETY: GetDesc writes its description through the binding's output storage.
                let desc = unsafe { output.GetDesc() }.map_err(|e| dxgi_error("GetDesc", e))?;
                if !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                let end = desc
                    .DeviceName
                    .iter()
                    .position(|&ch| ch == 0)
                    .unwrap_or(desc.DeviceName.len());
                let Some(bounds) = physical_bounds(&desc, end) else {
                    continue;
                };
                outputs.push(Output {
                    adapter: adapter.clone(),
                    output,
                    bounds,
                    name: String::from_utf16_lossy(&desc.DeviceName[..end]),
                });
            }
        }
        Ok(Self { factory, outputs })
    }
}

fn physical_bounds(desc: &DXGI_OUTPUT_DESC, name_len: usize) -> Option<ScreenRect> {
    // DXGI coordinates can be DPI-virtualized. The current display mode uses physical pixels.
    if (1..desc.DeviceName.len()).contains(&name_len) {
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: DeviceName is NUL-terminated and mode is writable with no driver extra bytes.
        let found = unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(desc.DeviceName.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut mode,
                Default::default(),
            )
        };
        if found.as_bool()
            && mode.dmFields.contains(DM_POSITION)
            && mode.dmPelsWidth > 0
            && mode.dmPelsHeight > 0
        {
            // SAFETY: DM_POSITION confirms that the display member of the union is initialized.
            let position = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
            return Some(ScreenRect {
                x: position.x,
                y: position.y,
                width: mode.dmPelsWidth,
                height: mode.dmPelsHeight,
            });
        }
    }
    // Rune runs per-monitor DPI-aware, so DXGI also reports physical pixels on that path.
    let rect = desc.DesktopCoordinates;
    let width = u32::try_from(i64::from(rect.right) - i64::from(rect.left)).ok()?;
    let height = u32::try_from(i64::from(rect.bottom) - i64::from(rect.top)).ok()?;
    Some(ScreenRect {
        x: rect.left,
        y: rect.top,
        width,
        height,
    })
}

#[derive(Debug, PartialEq)]
struct CropPlan {
    source: D3D11_BOX,
    dst_x: u32,
    dst_y: u32,
}

fn compute_crop_plan(rect: ScreenRect, output: ScreenRect) -> Option<CropPlan> {
    let (x, y) = (i64::from(rect.x), i64::from(rect.y));
    let (ox, oy) = (i64::from(output.x), i64::from(output.y));
    let left = x.max(ox);
    let top = y.max(oy);
    let right = (x + i64::from(rect.width)).min(ox + i64::from(output.width));
    let bottom = (y + i64::from(rect.height)).min(oy + i64::from(output.height));

    // A nonempty intersection bounds every offset by its rectangle's u32 extent.
    (left < right && top < bottom).then(|| CropPlan {
        source: pixel_box(
            (left - ox) as u32,
            (top - oy) as u32,
            (right - ox) as u32,
            (bottom - oy) as u32,
        ),
        dst_x: (left - x) as u32,
        dst_y: (top - y) as u32,
    })
}

fn select_output(
    rect: ScreenRect,
    outputs: impl Iterator<Item = ScreenRect>,
) -> Option<(usize, CropPlan)> {
    outputs
        .enumerate()
        .filter_map(|(index, output)| Some((index, compute_crop_plan(rect, output)?)))
        .max_by_key(|(index, crop)| {
            let area = u64::from(crop.source.right - crop.source.left)
                * u64::from(crop.source.bottom - crop.source.top);
            (area, std::cmp::Reverse(*index))
        })
}

fn pixel_box(left: u32, top: u32, right: u32, bottom: u32) -> D3D11_BOX {
    D3D11_BOX {
        left,
        top,
        right,
        bottom,
        front: 0,
        back: 1,
    }
}

// DXGI exposes the image in the output's unrotated surface orientation.
fn surface_box(b: D3D11_BOX, width: u32, height: u32, rotation: DXGI_MODE_ROTATION) -> D3D11_BOX {
    match rotation {
        DXGI_MODE_ROTATION_ROTATE90 => {
            pixel_box(height - b.bottom, b.left, height - b.top, b.right)
        }
        DXGI_MODE_ROTATION_ROTATE180 => pixel_box(
            width - b.right,
            height - b.bottom,
            width - b.left,
            height - b.top,
        ),
        DXGI_MODE_ROTATION_ROTATE270 => pixel_box(b.top, width - b.right, b.bottom, width - b.left),
        _ => b,
    }
}

struct CaptureSession {
    duplication: IDXGIOutputDuplication,
    snapshot: Option<ID3D11Texture2D>,
    staging: Option<StagingTexture>,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    output_index: usize,
    output_size: (u32, u32),
    rotation: DXGI_MODE_ROTATION,
    format: DXGI_FORMAT,
    initial_poll: bool,
    protected_content_masked: bool,
    last_crop: Option<ScreenRect>,
}

struct StagingTexture {
    texture: ID3D11Texture2D,
    size: (u32, u32),
}

impl CaptureSession {
    fn open(output_index: usize, output: &Output) -> Result<Self, String> {
        let mut device = None;
        let mut context = None;
        // SAFETY: The live adapter requires UNKNOWN with no software module. Both outputs
        // point to writable COM interface slots and no feature-level array is supplied.
        unsafe {
            D3D11CreateDevice(
                &output.adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(|e| dxgi_error("D3D11CreateDevice", e))?;
        let device = device.ok_or("D3D11 did not return a device")?;
        let context = context.ok_or("D3D11 did not return an immediate context")?;
        let output1: IDXGIOutput1 = output
            .output
            .cast()
            .map_err(|e| dxgi_error("IDXGIOutput1", e))?;
        // SAFETY: The device was created from the adapter that owns this output.
        let duplication = unsafe { output1.DuplicateOutput(&device) }
            .map_err(|e| dxgi_error("DuplicateOutput", e))?;
        // SAFETY: The duplication is live and GetDesc uses the binding's output storage.
        let desc = unsafe { duplication.GetDesc() };
        let format = desc.ModeDesc.Format;
        pixel_order(format)?;
        let rotation = desc.Rotation;
        if !matches!(
            rotation,
            DXGI_MODE_ROTATION_UNSPECIFIED
                | DXGI_MODE_ROTATION_IDENTITY
                | DXGI_MODE_ROTATION_ROTATE90
                | DXGI_MODE_ROTATION_ROTATE180
                | DXGI_MODE_ROTATION_ROTATE270
        ) {
            return Err(format!("Unsupported desktop rotation {}", rotation.0));
        }

        Ok(Self {
            duplication,
            snapshot: None,
            staging: None,
            context,
            device,
            output_index,
            output_size: (output.bounds.width, output.bounds.height),
            rotation,
            format,
            initial_poll: true,
            protected_content_masked: false,
            last_crop: None,
        })
    }

    fn capture(&mut self, rect: ScreenRect, crop: CropPlan) -> Result<Option<Vec<u8>>, String> {
        let updated = self.update_snapshot()?;
        let Some(snapshot) = &self.snapshot else {
            return Ok(None);
        };
        if !updated && self.last_crop == Some(rect) {
            return Ok(None);
        }

        let (width, height) = self.output_size;
        let source = surface_box(crop.source, width, height, self.rotation);
        let window = surface_box(
            pixel_box(0, 0, rect.width, rect.height),
            rect.width,
            rect.height,
            self.rotation,
        );
        let crop_width = crop.source.right - crop.source.left;
        let crop_height = crop.source.bottom - crop.source.top;
        let destination = surface_box(
            pixel_box(
                crop.dst_x,
                crop.dst_y,
                crop.dst_x + crop_width,
                crop.dst_y + crop_height,
            ),
            rect.width,
            rect.height,
            self.rotation,
        );

        // A quarter turn swaps the axes in staging. The number of pixels still matches the window.
        let size = (window.right, window.bottom);
        if self
            .staging
            .as_ref()
            .is_none_or(|staging| staging.size != size)
        {
            self.staging = Some(StagingTexture {
                texture: self.create_texture(size, true)?,
                size,
            });
        }
        let staging = &self.staging.as_ref().expect("staging initialized").texture;
        // SAFETY: Both textures are unmapped, single-sampled, and share the same format and
        // device. The crop fits the snapshot and the transformed offset fits the staging texture.
        unsafe {
            self.context.CopySubresourceRegion(
                staging,
                0,
                destination.left,
                destination.top,
                0,
                snapshot,
                0,
                Some(&source),
            );
        }
        let mapped = MappedTexture::read(&self.context, staging)?;
        let pixels = mapped.rgba(
            rect,
            &crop,
            destination,
            self.rotation,
            pixel_order(self.format)?,
        )?;
        self.last_crop = Some(rect);
        Ok(Some(pixels))
    }

    fn update_snapshot(&mut self) -> Result<bool, String> {
        let timeout = if std::mem::take(&mut self.initial_poll) {
            16
        } else {
            0
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: The previous frame has been released. Both outputs are writable for this call.
        match unsafe {
            self.duplication
                .AcquireNextFrame(timeout, &mut info, &mut resource)
        } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            Err(e) => return Err(dxgi_error("AcquireNextFrame", e)),
        }
        let frame = AcquiredFrame(Some(&self.duplication));
        let masked = info.ProtectedContentMaskedOut.as_bool();
        if self.snapshot.is_some()
            && info.LastPresentTime == 0
            && masked == self.protected_content_masked
        {
            // Pointer-only update. The cached desktop image is still current.
            frame.release()?;
            return Ok(false);
        }

        let source: ID3D11Texture2D = resource
            .ok_or("DXGI did not return the acquired desktop resource")?
            .cast()
            .map_err(|e| dxgi_error("ID3D11Texture2D", e))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: The acquired texture is held by the frame guard, and desc is writable.
        unsafe { source.GetDesc(&mut desc) };
        pixel_order(desc.Format)?;
        let (width, height) = self.output_size;
        let expected = surface_box(pixel_box(0, 0, width, height), width, height, self.rotation);
        if (desc.Width, desc.Height, desc.Format) != (expected.right, expected.bottom, self.format)
            || desc.SampleDesc.Count != 1
            || desc.SampleDesc.Quality != 0
            || desc.MipLevels != 1
            || desc.ArraySize != 1
        {
            return Err("DXGI desktop surface does not match the physical output; display configuration may have changed".to_owned());
        }
        if self.snapshot.is_none() {
            self.snapshot = Some(self.create_texture((desc.Width, desc.Height), false)?);
        }
        let snapshot = self.snapshot.as_ref().expect("snapshot initialized");
        // SAFETY: The resources are distinct textures on the same device with matching
        // dimensions, format, and sample layout. The source frame is still acquired.
        unsafe { self.context.CopyResource(snapshot, &source) };
        // Preserve Windows' masked pixels in the new snapshot.
        self.protected_content_masked = masked;
        frame.release()?;
        Ok(true)
    }

    fn create_texture(
        &self,
        (width, height): (u32, u32),
        staging: bool,
    ) -> Result<ID3D11Texture2D, String> {
        if width == 0 || height == 0 || width.max(height) > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION {
            return Err(format!(
                "Desktop texture dimensions {width}x{height} exceed D3D11 limits"
            ));
        }
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: self.format,
            Usage: D3D11_USAGE_DEFAULT,
            ..Default::default()
        };
        desc.SampleDesc.Count = 1;
        if staging {
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        }
        let mut texture = None;
        // SAFETY: desc is a live descriptor for a non-multisampled texture with no initial
        // data. The output is a writable COM interface slot.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|e| dxgi_error("CreateTexture2D", e))?;
        texture.ok_or_else(|| "D3D11 did not return a texture".to_owned())
    }
}

struct AcquiredFrame<'a>(Option<&'a IDXGIOutputDuplication>);

impl AcquiredFrame<'_> {
    fn release(mut self) -> Result<(), String> {
        self.release_if_held()
            .map_err(|e| dxgi_error("ReleaseFrame", e))
    }

    fn release_if_held(&mut self) -> windows::core::Result<()> {
        if let Some(duplication) = self.0.take() {
            // SAFETY: The guard is only constructed after a successful acquisition and consumes
            // its stored reference before releasing, so the frame is released exactly once.
            unsafe { duplication.ReleaseFrame() }?;
        }
        Ok(())
    }
}

impl Drop for AcquiredFrame<'_> {
    fn drop(&mut self) {
        let _ = self.release_if_held();
    }
}

struct MappedTexture<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
    mapping: D3D11_MAPPED_SUBRESOURCE,
}

impl<'a> MappedTexture<'a> {
    fn read(
        context: &'a ID3D11DeviceContext,
        texture: &'a ID3D11Texture2D,
    ) -> Result<Self, String> {
        let mut mapping = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: The staging texture is unmapped, CPU-readable, and owned by this context's
        // device. The mapping output points to writable storage.
        unsafe { context.Map(texture, 0, D3D11_MAP_READ, 0, Some(&mut mapping)) }
            .map_err(|e| dxgi_error("Map desktop crop", e))?;
        Ok(Self {
            context,
            texture,
            mapping,
        })
    }

    fn rgba(
        &self,
        rect: ScreenRect,
        crop: &CropPlan,
        copied: D3D11_BOX,
        rotation: DXGI_MODE_ROTATION,
        order: PixelOrder,
    ) -> Result<Vec<u8>, String> {
        let pitch = self.mapping.RowPitch as usize;
        let left = copied.left as usize * 4;
        let right = copied.right as usize * 4;
        if right > pitch
            || self.mapping.pData.is_null()
            || u64::from(copied.bottom - 1) * pitch as u64 + right as u64 > isize::MAX as u64
        {
            return Err("D3D11 returned an invalid desktop crop mapping".to_owned());
        }

        let stride = rect.width as usize * 4;
        let mut rgba = vec![0; stride * rect.height as usize];
        let start_x = crop.dst_x as usize;
        let start_y = crop.dst_y as usize;
        let width = (crop.source.right - crop.source.left) as usize;
        let height = (crop.source.bottom - crop.source.top) as usize;
        for (y, row) in (copied.top..copied.bottom).enumerate() {
            let offset = row as usize * pitch + left;
            // SAFETY: Map supplies the base pointer and pitch. This slice is confined to
            // the initialized, copied columns of this row and does not outlive the map.
            let src = unsafe {
                slice::from_raw_parts(self.mapping.pData.cast::<u8>().add(offset), right - left)
            };
            if matches!(
                rotation,
                DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED
            ) {
                let start = (start_y + y) * stride + start_x * 4;
                let dst = &mut rgba[start..start + width * 4];
                match order {
                    PixelOrder::Bgra => bgra_to_rgba_row(src, dst),
                    PixelOrder::Rgba => {
                        dst.copy_from_slice(src);
                        for pixel in dst.as_chunks_mut::<4>().0 {
                            pixel[3] = 255;
                        }
                    }
                }
            } else {
                for (x, pixel) in src.as_chunks::<4>().0.iter().enumerate() {
                    let (dx, dy) = match rotation {
                        DXGI_MODE_ROTATION_ROTATE90 => (y, height - 1 - x),
                        DXGI_MODE_ROTATION_ROTATE180 => (width - 1 - x, height - 1 - y),
                        _ => (width - 1 - y, x), // ROTATE270
                    };
                    let start = (start_y + dy) * stride + (start_x + dx) * 4;
                    rgba[start..start + 4].copy_from_slice(&order.opaque_rgba(pixel));
                }
            }
        }

        extend_edges(&mut rgba, stride, start_x, start_y, width, height);
        Ok(rgba)
    }
}

impl Drop for MappedTexture<'_> {
    fn drop(&mut self) {
        // SAFETY: This guard owns a successful map of subresource 0 of this texture.
        unsafe { self.context.Unmap(self.texture, 0) };
    }
}

#[derive(Clone, Copy)]
enum PixelOrder {
    Bgra,
    Rgba,
}

impl PixelOrder {
    fn opaque_rgba(self, pixel: &[u8; 4]) -> [u8; 4] {
        match self {
            Self::Bgra => [pixel[2], pixel[1], pixel[0], 255],
            Self::Rgba => [pixel[0], pixel[1], pixel[2], 255],
        }
    }
}

fn pixel_order(format: DXGI_FORMAT) -> Result<PixelOrder, String> {
    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => Ok(PixelOrder::Bgra),
        DXGI_FORMAT_R8G8B8A8_UNORM => Ok(PixelOrder::Rgba),
        _ => Err(format!(
            "Unsupported DXGI desktop format {} (expected BGRA8 or RGBA8; HDR formats are unsupported)",
            format.0
        )),
    }
}

fn bgra_to_rgba_row(source: &[u8], destination: &mut [u8]) {
    for (src, dst) in source
        .as_chunks::<4>()
        .0
        .iter()
        .zip(destination.as_chunks_mut::<4>().0)
    {
        *dst = PixelOrder::Bgra.opaque_rgba(src);
    }
}

fn extend_edges(rgba: &mut [u8], stride: usize, x: usize, y: usize, width: usize, height: usize) {
    let left = x * 4;
    let right = (x + width) * 4;
    for row in rgba.chunks_exact_mut(stride).skip(y).take(height) {
        let (prefix, rest) = row.split_at_mut(left);
        let (visible, suffix) = rest.split_at_mut(right - left);
        let visible = visible.as_chunks::<4>().0;
        for pixel in prefix.as_chunks_mut::<4>().0 {
            *pixel = visible[0];
        }
        for pixel in suffix.as_chunks_mut::<4>().0 {
            *pixel = visible[visible.len() - 1];
        }
    }
    for row in 0..y {
        rgba.copy_within(y * stride..(y + 1) * stride, row * stride);
    }
    let bottom = y + height;
    for row in bottom..rgba.len() / stride {
        rgba.copy_within((bottom - 1) * stride..bottom * stride, row * stride);
    }
}

fn dxgi_error(operation: &str, error: Error) -> String {
    let reason = match error.code() {
        E_ACCESSDENIED => "access denied, possibly because the secure desktop is active",
        DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => {
            "desktop duplication is unavailable; the session may have reached its duplicator limit"
        }
        DXGI_ERROR_UNSUPPORTED => {
            "desktop duplication is unsupported by this display mode or session"
        }
        DXGI_ERROR_ACCESS_LOST => {
            "desktop duplication access lost after a desktop or display change"
        }
        DXGI_ERROR_DEVICE_REMOVED => "graphics device was removed",
        DXGI_ERROR_DEVICE_RESET => "graphics device was reset",
        DXGI_ERROR_SESSION_DISCONNECTED => "desktop session was disconnected",
        _ => return format!("{operation} failed: {error}"),
    };
    format!(
        "{operation} failed: {reason} ({:#010x})",
        error.code().0 as u32
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> ScreenRect {
        ScreenRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn selects_largest_intersection_on_left_top_or_primary() {
        let outputs = [
            rect(0, 0, 100, 100),
            rect(-80, 0, 80, 100),
            rect(0, -70, 100, 70),
        ];
        let selected = |window| select_output(window, outputs.into_iter()).map(|(index, _)| index);
        assert_eq!(selected(rect(-20, 10, 30, 20)), Some(1));
        assert_eq!(selected(rect(20, -30, 40, 40)), Some(2));
        assert_eq!(selected(rect(-10, 20, 40, 30)), Some(0));
        assert_eq!(selected(rect(-10, 20, 20, 30)), Some(0));
        assert_eq!(selected(rect(-25, -25, 20, 20)), None);
    }

    #[test]
    fn crop_clamps_source_on_all_edges_and_offsets_destination() {
        let monitor = rect(-100, -80, 80, 60);
        assert_eq!(
            compute_crop_plan(rect(-110, -100, 33, 35), monitor),
            Some(CropPlan {
                source: pixel_box(0, 0, 23, 15),
                dst_x: 10,
                dst_y: 20
            })
        );
        assert_eq!(
            compute_crop_plan(rect(-30, -25, 20, 20), monitor),
            Some(CropPlan {
                source: pixel_box(70, 55, 80, 60),
                dst_x: 0,
                dst_y: 0
            })
        );
        assert_eq!(compute_crop_plan(rect(-20, -50, 20, 20), monitor), None);
        assert_eq!(compute_crop_plan(rect(-85, -70, 0, 20), monitor), None);
        assert_eq!(
            compute_crop_plan(
                rect(i32::MAX - 2, i32::MAX - 3, 16, 16),
                rect(i32::MAX - 4, i32::MAX - 8, 4, 8)
            ),
            Some(CropPlan {
                source: pixel_box(2, 5, 4, 8),
                dst_x: 0,
                dst_y: 0
            })
        );
    }

    #[test]
    fn rotates_crop_bounds_in_surface_coordinates() {
        let crop = pixel_box(1, 2, 4, 6);
        assert_eq!(surface_box(crop, 7, 9, DXGI_MODE_ROTATION_IDENTITY), crop);
        assert_eq!(
            surface_box(crop, 7, 9, DXGI_MODE_ROTATION_ROTATE90),
            pixel_box(3, 1, 7, 4)
        );
        assert_eq!(
            surface_box(crop, 7, 9, DXGI_MODE_ROTATION_ROTATE180),
            pixel_box(3, 3, 6, 7)
        );
        assert_eq!(
            surface_box(crop, 7, 9, DXGI_MODE_ROTATION_ROTATE270),
            pixel_box(2, 3, 6, 6)
        );
    }

    #[test]
    fn bgra_swizzles_channels_and_ignores_row_padding() {
        let source = [
            1, 2, 3, 0, 11, 12, 13, 42, 99, 99, 99, 99, 4, 5, 6, 7, 14, 15, 16, 0,
        ];
        let mut destination = [0; 16];
        bgra_to_rgba_row(&source[..12], &mut destination[..8]);
        bgra_to_rgba_row(&source[12..], &mut destination[8..]);
        assert_eq!(
            destination,
            [3, 2, 1, 255, 13, 12, 11, 255, 6, 5, 4, 255, 16, 15, 14, 255]
        );
        assert_eq!(PixelOrder::Rgba.opaque_rgba(&[3, 2, 1, 0]), [3, 2, 1, 255]);
    }

    #[test]
    fn extends_visible_edge_pixels_into_overhang() {
        let mut pixels = [0; 4 * 4 * 3];
        let a = [1, 2, 3, 255];
        let b = [4, 5, 6, 255];
        pixels[20..24].copy_from_slice(&a);
        pixels[24..28].copy_from_slice(&b);
        extend_edges(&mut pixels, 16, 1, 1, 2, 1);
        assert_eq!(pixels, [a, a, b, b].concat().repeat(3).as_slice());
    }

    #[test]
    fn pause_resets_capture_state_and_preserves_revision() {
        let mut capturer = DxgiDesktopCapturer {
            output_name: String::from(r"\\.\DISPLAY2"),
            revision: 17,
            ..Default::default()
        };
        capturer.pause();
        capturer.pause();
        assert_eq!(capturer.active_output_name(), "Uninitialized");
        assert!(capturer.inventory.is_none());
        assert!(capturer.session.is_none());
        assert_eq!(capturer.revision, 17);
    }
}
