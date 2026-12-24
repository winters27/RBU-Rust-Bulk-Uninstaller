//! Safe extraction of shell icons into RGBA8 pixels.

use crate::local_file::{resolve_local_file, LocalFile};
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use std::io::BufReader;

use image::{ImageFormat, ImageReader, Limits};
use rbu_core::util::expand_env_vars;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::Shell::{ExtractIconExW, SHDefExtractIconW};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, LoadImageW, HICON, ICONINFO, IMAGE_ICON, LR_LOADFROMFILE,
};

use crate::error::Win32Error;

// Exact 40px and 20px mip levels for rows and room for the 36pt inspector at 200%.
const ICON_EDGE: u32 = 80;

/// Decoded icon pixels. Rows are top-down and channels are unmultiplied RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Extracts the icon referenced by a registry `DisplayIcon` value.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32IconExtractor;

impl Win32IconExtractor {
    pub fn new() -> Self {
        Self
    }

    pub fn extract_display_icon(&self, spec: &str) -> Result<IconImage, Win32Error> {
        let parsed = parse_icon_spec(spec)
            .ok_or_else(|| Win32Error::Message(format!("invalid icon spec: {spec}")))?;
        if parsed
            .path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            return load_png(&parsed.path);
        }
        let path = local_icon_file(&parsed.path)
            .ok_or_else(|| Win32Error::Message("icon is not a local file".into()))?;
        if is_ico(&path) {
            let load = |edge| image_from_icon(&load_ico(&path, edge)?)?.visible();
            return load(ICON_EDGE as i32).or_else(|_| load(32));
        }
        let load = |index| {
            extract_large_icon(&path, index)
                .and_then(|icon| image_from_icon(&icon)?.visible())
                .or_else(|_| image_from_icon(&extract_icon(&path, index)?)?.visible())
        };
        match load(parsed.index) {
            Err(_) if parsed.index != 0 => load(0),
            result => result,
        }
    }
}

impl IconImage {
    fn visible(mut self) -> Result<Self, Win32Error> {
        if self.width.max(self.height) > ICON_EDGE {
            let pixels = image::RgbaImage::from_raw(self.width, self.height, self.rgba)
                .ok_or_else(|| Win32Error::Message("invalid icon buffer".into()))?;
            let scaled = image::DynamicImage::ImageRgba8(pixels)
                .thumbnail(ICON_EDGE, ICON_EDGE)
                .into_rgba8();
            self.width = scaled.width();
            self.height = scaled.height();
            self.rgba = scaled.into_raw();
        }
        if self
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] != 0)
        {
            Ok(self)
        } else {
            Err(Win32Error::Message("icon has no visible pixels".into()))
        }
    }
}

fn local_icon_file(path: &Path) -> Option<PathBuf> {
    match resolve_local_file(path, 8)? {
        LocalFile::Present(path) => Some(path),
        LocalFile::Missing => None,
    }
}

fn load_png(path: &Path) -> Result<IconImage, Win32Error> {
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    let base = stem
        .and_then(|stem| stem.rsplit_once(".scale-"))
        .filter(|(name, scale)| !name.is_empty() && scale.parse::<u16>().is_ok())
        .map(|(name, _)| path.with_file_name(format!("{name}.png")))
        .unwrap_or_else(|| path.to_path_buf());
    let mut candidates = vec![base.with_extension("scale-200.png"), path.to_path_buf()];
    candidates.extend(
        [400, 150, 125, 100].map(|scale| base.with_extension(format!("scale-{scale}.png"))),
    );
    for candidate in candidates {
        if let Some(file) = local_icon_file(&candidate) {
            if let Ok(icon) = decode_png(&file) {
                return Ok(icon);
            }
        }
    }
    Err(Win32Error::Message("no usable local logo asset".into()))
}

fn decode_png(path: &Path) -> Result<IconImage, Win32Error> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > 4 * 1024 * 1024 {
        return Err(Win32Error::Message("icon file is too large".into()));
    }
    let mut reader = ImageReader::with_format(BufReader::new(file), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|err| Win32Error::Message(err.to_string()))?;
    let pixels = decoded.into_rgba8();
    IconImage {
        width: pixels.width(),
        height: pixels.height(),
        rgba: pixels.into_raw(),
    }
    .visible()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IconSpec {
    path: PathBuf,
    index: i32,
}

/// Split display paths identically for cache keys and Win32 extraction.
pub fn split_icon_spec(raw: &str) -> (&str, i32) {
    let trimmed = raw.trim().trim_start_matches('@').trim();
    let trimmed = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);
    let (path, index) = trimmed
        .rsplit_once(',')
        .and_then(|(path, suffix)| suffix.trim().parse::<i32>().ok().map(|index| (path, index)))
        .unwrap_or((trimmed, 0));
    (path.trim().trim_matches('"').trim(), index)
}

fn parse_icon_spec(raw: &str) -> Option<IconSpec> {
    let (path_text, index) = split_icon_spec(raw);
    if path_text.is_empty() {
        return None;
    }

    Some(IconSpec {
        path: PathBuf::from(expand_env_vars(path_text)),
        index,
    })
}

fn is_ico(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ico"))
}

fn load_ico(path: &Path, edge: i32) -> Result<OwnedIcon, Win32Error> {
    let wide = wide(path);
    // SAFETY: `wide` is null-terminated and points into a live Vec for the
    // duration of the call. The returned handle is owned by `OwnedIcon`.
    let handle = unsafe {
        LoadImageW(
            None,
            PCWSTR(wide.as_ptr()),
            IMAGE_ICON,
            edge,
            edge,
            LR_LOADFROMFILE,
        )
    }
    .map_err(Win32Error::from)?;
    let icon = HICON(handle.0);
    if icon.is_invalid() {
        return Err(Win32Error::Message(format!(
            "LoadImageW returned no icon for {}",
            path.display()
        )));
    }
    Ok(OwnedIcon(icon))
}

fn extract_large_icon(path: &Path, index: i32) -> Result<OwnedIcon, Win32Error> {
    let wide = wide(path);
    let mut large = HICON::default();
    // SAFETY: the path and output slot are live for the call. The low word
    // requests the large size only. OwnedIcon releases the returned handle.
    let result = unsafe {
        SHDefExtractIconW(
            PCWSTR(wide.as_ptr()),
            index,
            0,
            Some(&mut large),
            None,
            ICON_EDGE,
        )
    };
    if large.is_invalid() {
        return Err(Win32Error::Message("no large icon".into()));
    }
    let icon = OwnedIcon(large);
    result.ok()?;
    Ok(icon)
}

fn extract_icon(path: &Path, index: i32) -> Result<OwnedIcon, Win32Error> {
    let wide = wide(path);
    let mut large = HICON::default();
    let mut small = HICON::default();
    // SAFETY: `wide` is null-terminated, and both out-pointers refer to local
    // HICON values that stay alive for the call. Negative indices are passed
    // through as resource identifiers, which ExtractIconExW supports.
    let count = unsafe {
        ExtractIconExW(
            PCWSTR(wide.as_ptr()),
            index,
            Some(&mut large),
            Some(&mut small),
            1,
        )
    };
    let large = (!large.is_invalid()).then(|| OwnedIcon(large));
    let small = (!small.is_invalid()).then(|| OwnedIcon(small));
    if count == 0 || count == u32::MAX {
        return Err(Win32Error::Message(format!(
            "no icon at {} index {index}",
            path.display()
        )));
    }
    large
        .or(small)
        .ok_or_else(|| Win32Error::Message("no usable icon handle".into()))
}

fn image_from_icon(icon: &OwnedIcon) -> Result<IconImage, Win32Error> {
    let mut info = ICONINFO::default();
    // SAFETY: `icon` is a live HICON and `info` is a valid out pointer.
    unsafe { GetIconInfo(icon.0, &mut info) }?;
    let color = OwnedBitmap(info.hbmColor);
    let mask = OwnedBitmap(info.hbmMask);
    if info.hbmColor.is_invalid() {
        return Err(Win32Error::Message(
            "monochrome icons are not supported".into(),
        ));
    }

    let mut bitmap = BITMAP::default();
    // SAFETY: `bitmap` is a valid out pointer and the color bitmap is live.
    let copied = unsafe {
        GetObjectW(
            HGDIOBJ(color.0 .0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bitmap as *mut _ as *mut c_void),
        )
    };
    if copied == 0 || bitmap.bmWidth <= 0 || bitmap.bmHeight <= 0 {
        return Err(Win32Error::last());
    }
    let width = u32::try_from(bitmap.bmWidth)
        .map_err(|_| Win32Error::Message("icon width is invalid".into()))?;
    let height = u32::try_from(bitmap.bmHeight)
        .map_err(|_| Win32Error::Message("icon height is invalid".into()))?;
    if width == 0 || height == 0 || width > 512 || height > 512 {
        return Err(Win32Error::Message(format!(
            "icon dimensions are unsupported: {width}x{height}"
        )));
    }

    // SAFETY: CreateCompatibleDC with no source returns a private memory DC.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return Err(Win32Error::last());
    }
    let dc = OwnedDc(dc);

    let color_pixels = read_pixels(dc.0, color.0, width, height)?;
    let mask_pixels = if mask.0.is_invalid() {
        None
    } else {
        read_pixels(dc.0, mask.0, width, height).ok()
    };

    Ok(IconImage {
        width,
        height,
        rgba: rgba_from_bgra(width, height, color_pixels, mask_pixels.as_deref()),
    })
}

fn read_pixels(dc: HDC, bitmap: HBITMAP, width: u32, height: u32) -> Result<Vec<u8>, Win32Error> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(width)
                .map_err(|_| Win32Error::Message("icon width is invalid".into()))?,
            biHeight: -i32::try_from(height)
                .map_err(|_| Win32Error::Message("icon height is invalid".into()))?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: the DIB header describes `pixels` exactly, the bitmap is live,
    // and `dc` is a compatible device context.
    let lines = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            height,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return Err(Win32Error::last());
    }
    Ok(pixels)
}

fn rgba_from_bgra(width: u32, height: u32, mut color: Vec<u8>, mask: Option<&[u8]>) -> Vec<u8> {
    let pixel_count = width as usize * height as usize;
    color.truncate(pixel_count * 4);
    let has_alpha = color
        .as_chunks::<4>()
        .0
        .iter()
        .any(|&[_, _, _, alpha]| alpha != 0);

    for (index, pixel) in color
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
        .take(pixel_count)
    {
        let blue = pixel[0];
        let green = pixel[1];
        let red = pixel[2];
        let alpha = if has_alpha {
            pixel[3]
        } else {
            mask.and_then(|pixels| pixels.get(index * 4))
                .map_or(255, |value| if *value == 0 { 255 } else { 0 })
        };
        if alpha != 0 {
            pixel[0] = red;
            pixel[1] = green;
            pixel[2] = blue;
            pixel[3] = alpha;
        } else {
            pixel.fill(0);
        }
    }
    color
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // SAFETY: this handle was created by an icon extraction API and
        // is destroyed exactly once here.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

struct OwnedBitmap(HBITMAP);

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: this bitmap came from GetIconInfo and is owned here.
            let _ = unsafe { DeleteObject(HGDIOBJ(self.0 .0)) };
        }
    }
}

struct OwnedDc(HDC);

impl Drop for OwnedDc {
    fn drop(&mut self) {
        // SAFETY: this DC was created by CreateCompatibleDC in this module.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::{local_icon_file, parse_icon_spec, rgba_from_bgra, Win32IconExtractor};
    use std::path::PathBuf;

    #[test]
    fn parses_signed_indices_and_quotes() {
        let spec = parse_icon_spec(r#"  "C:\Program Files\App\app.exe",-101  "#).unwrap();
        assert_eq!(spec.path, PathBuf::from(r"C:\Program Files\App\app.exe"));
        assert_eq!(spec.index, -101);
    }

    #[test]
    fn keeps_commas_inside_paths() {
        let spec = parse_icon_spec(r"C:\odd,dir\app.exe,7").unwrap();
        assert_eq!(spec.path, PathBuf::from(r"C:\odd,dir\app.exe"));
        assert_eq!(spec.index, 7);
    }

    #[test]
    fn converts_bgra_and_mask_alpha() {
        let color = [10, 20, 30, 0, 40, 50, 60, 0];
        let mask = [0u8, 0, 0, 0, 255, 0, 0, 0];
        let rgba = rgba_from_bgra(2, 1, color.to_vec(), Some(&mask));
        assert_eq!(&rgba[0..4], &[30, 20, 10, 255]);
        assert_eq!(&rgba[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn keeps_real_alpha() {
        let color = [1, 2, 3, 128];
        let rgba = rgba_from_bgra(1, 1, color.to_vec(), None);
        assert_eq!(rgba, vec![3, 2, 1, 128]);
    }

    #[test]
    fn parses_resource_prefix_and_whole_quoted_index() {
        let spec = parse_icon_spec(r#"@"C:\Apps\demo.dll,-121""#).unwrap();
        assert_eq!(spec.path, PathBuf::from(r"C:\Apps\demo.dll"));
        assert_eq!(spec.index, -121);
    }

    #[test]
    fn rejects_network_paths_devices_and_relative_searches() {
        for path in [
            r"\\host\share\app.ico",
            r"\\?\UNC\host\app.exe",
            r"\\.\pipe\logo",
            "https://example.invalid/logo.png",
            r"C:app.exe",
            "app.exe",
            r"C:\Windows\..\Windows\explorer.exe",
            r"C:\Windows\explorer.exe:logo",
        ] {
            assert!(local_icon_file(path.as_ref()).is_none(), "{path}");
        }
    }

    #[test]
    fn rejects_remote_link_targets_before_resolving_the_tail() {
        for target in [
            r"\\host\share",
            r"\\?\UNC\host\share",
            r"\??\UNC\host\share",
            r"\\.\pipe\path",
        ] {
            assert!(crate::local_file::redirected_file(
                r"C:\apps\current".as_ref(),
                target.as_ref(),
                "logo.png".as_ref(),
                7
            )
            .is_none());
        }
    }

    #[test]
    fn resolves_local_junctions_with_a_hop_limit() {
        let dir = tempfile::tempdir().unwrap();
        let version = dir.path().join("version");
        std::fs::create_dir(&version).unwrap();
        let logo = version.join("icon.png");
        image::RgbaImage::from_pixel(32, 32, image::Rgba([10, 20, 30, 255]))
            .save(&logo)
            .unwrap();
        let result = std::process::Command::new("cmd")
            .current_dir(dir.path())
            .args(["/D", "/C", "mklink", "/J", "current", "version"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let link = dir.path().join(r"current\icon.png");
        assert!(super::resolve_local_file(&link, 0).is_none());
        let resolved = local_icon_file(&link).unwrap();
        assert_eq!(resolved, local_icon_file(&logo).unwrap());
        let verbatim = logo.canonicalize().unwrap();
        assert_eq!(local_icon_file(&verbatim), Some(resolved));
        let icon = Win32IconExtractor::new()
            .extract_display_icon(link.to_str().unwrap())
            .unwrap();
        assert_eq!(&icon.rgba[..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn resolves_scaled_assets_when_logo_path_is_logical() {
        let dir = tempfile::tempdir().unwrap();
        let logo = dir.path().join("StoreLogo.png");
        image::RgbaImage::from_pixel(32, 32, image::Rgba([20, 10, 30, 255]))
            .save(logo.with_extension("scale-200.png"))
            .unwrap();
        let icon = Win32IconExtractor::new()
            .extract_display_icon(logo.to_str().unwrap())
            .unwrap();
        assert_eq!(&icon.rgba[..4], &[20, 10, 30, 255]);
    }

    #[test]
    fn high_dpi_prefers_larger_assets_but_falls_back_if_unusable() {
        let dir = tempfile::tempdir().unwrap();
        let logo = dir.path().join("StoreLogo.scale-100.png");
        let larger = dir.path().join("StoreLogo.scale-200.png");
        image::RgbaImage::from_pixel(44, 44, image::Rgba([10, 20, 30, 255]))
            .save(&logo)
            .unwrap();
        image::RgbaImage::from_pixel(88, 88, image::Rgba([90, 80, 70, 255]))
            .save(&larger)
            .unwrap();
        let extract = || {
            Win32IconExtractor::new()
                .extract_display_icon(logo.to_str().unwrap())
                .unwrap()
        };
        let icon = extract();
        assert_eq!(icon.width, super::ICON_EDGE);
        assert_eq!(&icon.rgba[..4], &[90, 80, 70, 255]);
        std::fs::write(larger, b"truncated").unwrap();
        assert_eq!(extract().width, 44);
    }

    #[test]
    fn multi_size_ico_has_enough_pixels_for_the_inspector_at_double_scale() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.ico");
        std::fs::write(&file, include_bytes!("../../../assets/rbu.ico")).unwrap();
        let image = Win32IconExtractor::new()
            .extract_display_icon(file.to_str().unwrap())
            .unwrap();
        assert_eq!(
            (image.width, image.height),
            (super::ICON_EDGE, super::ICON_EDGE)
        );
    }

    #[test]
    fn bounds_and_decodes_local_package_logos() {
        let dir = tempfile::tempdir().unwrap();
        let logo = dir.path().join("Store Logo.PNG");
        let spec = logo.to_str().unwrap();
        let extract = || Win32IconExtractor::new().extract_display_icon(spec);
        image::RgbaImage::from_pixel(64, 64, image::Rgba([10, 20, 30, 255]))
            .save(&logo)
            .unwrap();
        let icon = extract().unwrap();
        assert_eq!((icon.width, icon.height), (64, 64));
        assert_eq!(&icon.rgba[..4], &[10, 20, 30, 255]);
        image::RgbaImage::new(64, 64).save(&logo).unwrap();
        assert!(extract().is_err(), "invisible logos must allow fallback");
        image::RgbaImage::from_pixel(1025, 1, image::Rgba([0, 0, 0, 255]))
            .save(&logo)
            .unwrap();
        assert!(
            extract().is_err(),
            "oversized logos must fail before decoding"
        );
        std::fs::write(&logo, b"not a PNG").unwrap();
        assert!(extract().is_err());
    }
}
