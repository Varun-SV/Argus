//! Pictures of windows. Only these are in them, and never what else is on the desktop.

use std::io;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng,
    GUID_WICPixelFormat24bppBGR, IWICBitmapSource, IWICImagingFactory, WICBitmapEncoderNoCache,
    WICBitmapInterpolationModeFant,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_CUR, STREAM_SEEK_SET,
};
use windows::core::Interface as _;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, SRCCOPY, SelectObject,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;

use super::WindowId;
use super::windows::place_of;

/// A window that doesn't draw itself keeps nobody longer than this.
const LIMIT: Duration = Duration::from_secs(5);
/// Most pixels of a picture. Two windows can be on screens far apart.
const LARGEST: i64 = 64 * 1024 * 1024;
/// Also what the program itself doesn't draw, such as video.
const WHOLE: u32 = 2;
/// What is between the windows.
const GREY: u8 = 0x80;

/// What kind of picture it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    /// PNG, as it is.
    Exact,
    /// JPEG, not wider than this many pixels.
    Small(u32),
}

/// A picture of these windows, the topmost one first. `None` if they don't show anything.
#[must_use]
pub fn take(windows: &[WindowId], how: Picture) -> Option<Vec<u8>> {
    let windows = windows.to_vec();
    super::within(
        LIMIT,
        move || {
            let drawn = draw(&windows)?;
            encode(&drawn, how).ok()
        },
        || false,
    )?
}

/// Three bytes for each pixel: blue, green and red. No line has anything after its pixels.
struct Drawn {
    width: i32,
    height: i32,
    pixels: Vec<u8>,
}

fn draw(windows: &[WindowId]) -> Option<Drawn> {
    let places = windows
        .iter()
        .filter_map(|window| Some((*window, place_of(*window)?)));
    let mut places: Vec<_> = places.collect();
    let around = |places: &[(WindowId, (RECT, RECT))]| {
        let seen = places.iter().map(|(_, (_, seen))| *seen);
        seen.reduce(|a, b| RECT {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
    };
    let size = |all: &RECT| (all.right - all.left, all.bottom - all.top);
    let mut all = around(&places)?;
    let pixels = |(width, height): (i32, i32)| i64::from(width) * i64::from(height);
    if pixels(size(&all)) > LARGEST {
        places.truncate(1);
        all = around(&places)?;
    }
    let (width, height) = size(&all);
    if pixels((width, height)) > LARGEST {
        return None;
    }
    let canvas = Canvas::new(width, height).ok()?;
    canvas.fill(GREY);
    let mut is_empty = true;
    for (window, (whole, seen)) in places.into_iter().rev() {
        let one = Canvas::new(whole.right - whole.left, whole.bottom - whole.top).ok()?;
        one.fill(GREY);
        let is_drawn = [WHOLE, 0].into_iter().any(|flags| {
            // SAFETY: the picture is there, and Windows checks the number of the window.
            #[allow(unsafe_code)]
            let result = unsafe { PrintWindow(window.handle(), one.context, flags) };
            // Windows also says so when it has drawn nothing.
            result != 0 && one.pixels().iter().any(|byte| *byte != GREY)
        });
        if !is_drawn {
            continue;
        }
        let (width, height) = size(&seen);
        // SAFETY: both pictures are there, and Windows checks the edges.
        #[allow(unsafe_code)]
        let copied = unsafe {
            BitBlt(
                canvas.context,
                seen.left - all.left,
                seen.top - all.top,
                width,
                height,
                one.context,
                seen.left - whole.left,
                seen.top - whole.top,
                SRCCOPY,
            )
        };
        is_empty &= copied == 0;
    }
    (!is_empty).then(|| Drawn {
        width,
        height,
        pixels: canvas.pixels(),
    })
}

/// A picture in memory that Windows can draw into.
struct Canvas {
    context: HDC,
    bitmap: HBITMAP,
    /// What the context had before.
    before: HGDIOBJ,
    bytes: *mut u8,
    length: usize,
}

impl Canvas {
    fn new(width: i32, height: i32) -> io::Result<Self> {
        // The part of Windows that draws the desktop only knows pixels of four bytes.
        let length = BYTES * count(width) * count(height);
        let about = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).map_err(io::Error::other)?,
                biWidth: width,
                // The first line is the one at the top.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bytes = null_mut();
        // SAFETY: the pointers are those of values that are there during the calls. What was
        // made before one fails is given back.
        #[allow(unsafe_code)]
        unsafe {
            let context = CreateCompatibleDC(null_mut());
            if context.is_null() {
                return Err(io::Error::last_os_error());
            }
            let bitmap = CreateDIBSection(
                context,
                &raw const about,
                DIB_RGB_COLORS,
                &raw mut bytes,
                null_mut(),
                0,
            );
            if bitmap.is_null() || bytes.is_null() {
                let error = io::Error::last_os_error();
                DeleteDC(context);
                return Err(error);
            }
            let before = SelectObject(context, bitmap);
            Ok(Self {
                context,
                bitmap,
                before,
                bytes: bytes.cast(),
                length,
            })
        }
    }

    fn fill(&self, value: u8) {
        // SAFETY: the picture has so many bytes, and nobody else uses them now.
        #[allow(unsafe_code)]
        unsafe {
            self.bytes.write_bytes(value, self.length);
        }
    }

    fn pixels(&self) -> Vec<u8> {
        // SAFETY: as above. Everything is drawn after the first call.
        #[allow(unsafe_code)]
        let bytes = unsafe {
            GdiFlush();
            std::slice::from_raw_parts(self.bytes, self.length)
        };
        // The fourth byte means nothing.
        let (pixels, _) = bytes.as_chunks::<BYTES>();
        let colors = pixels.iter().flat_map(|pixel| &pixel[..3]);
        colors.copied().collect()
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: all three are there, and nobody uses them after this.
        #[allow(unsafe_code)]
        unsafe {
            SelectObject(self.context, self.before);
            DeleteObject(self.bitmap);
            DeleteDC(self.context);
        }
    }
}

/// The bytes of a pixel while it is drawn.
const BYTES: usize = 4;

fn count(number: i32) -> usize {
    usize::try_from(number).unwrap_or_default()
}

fn encode(drawn: &Drawn, how: Picture) -> windows::core::Result<Vec<u8>> {
    let number = |number: i32| u32::try_from(number).unwrap_or_default();
    let (width, height) = (number(drawn.width), number(drawn.height));
    let most = match how {
        Picture::Exact => width,
        Picture::Small(most) => most.min(width).max(1),
    };
    let size = (most, (height * most / width.max(1)).max(1));
    let form = match how {
        Picture::Exact => &GUID_ContainerFormatPng,
        Picture::Small(_) => &GUID_ContainerFormatJpeg,
    };
    // SAFETY: these are methods of objects that are there, and the pointers are those of values
    // that are there during the calls.
    #[allow(unsafe_code)]
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let line = width * 3;
        let colors = &GUID_WICPixelFormat24bppBGR;
        let bitmap = factory.CreateBitmapFromMemory(width, height, colors, line, &drawn.pixels)?;
        let source: IWICBitmapSource = if size == (width, height) {
            bitmap.cast()?
        } else {
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&bitmap, size.0, size.1, WICBitmapInterpolationModeFant)?;
            scaler.cast()?
        };
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        let encoder = factory.CreateEncoder(form, null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&raw mut frame, null_mut())?;
        let frame = frame.ok_or_else(windows::core::Error::empty)?;
        frame.Initialize(None)?;
        frame.SetSize(size.0, size.1)?;
        let mut wanted = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&raw mut wanted)?;
        frame.WriteSource(&source, null())?;
        frame.Commit()?;
        encoder.Commit()?;
        let mut length = 0;
        stream.Seek(0, STREAM_SEEK_CUR, Some(&raw mut length))?;
        let mut bytes = vec![0; usize::try_from(length).unwrap_or_default()];
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let room = u32::try_from(bytes.len()).unwrap_or_default();
        let mut read = 0;
        stream
            .Read(bytes.as_mut_ptr().cast(), room, Some(&raw mut read))
            .ok()?;
        bytes.truncate(usize::try_from(read).unwrap_or_default());
        Ok(bytes)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a broken test should stop
mod tests {
    use std::process::Command;
    use std::thread;
    use std::time::Instant;

    use super::*;
    use crate::desktop::windows_of;
    use crate::process::{Console, Program};

    /// Windows says that it has drawn a window even if it has not.
    #[test]
    fn a_window_is_in_its_picture() {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\argus-adapters\tests\windows\forms.ps1"
        );
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script]);
        let program = Program::start(command, Console::Hidden).unwrap();
        let began = Instant::now();
        loop {
            let windows = windows_of(&program.processes().unwrap()).unwrap();
            let windows: Vec<WindowId> = windows.iter().map(|window| window.id).collect();
            let drawn = super::super::within(LIMIT, move || draw(&windows), || false).flatten();
            // A window is light, and what is written in it is dark.
            let share = |is_so: fn(&u8) -> bool| {
                let pixels = drawn.as_ref().map_or(&[][..], |drawn| &drawn.pixels);
                pixels.iter().filter(|byte| is_so(byte)).count() * 1000 / pixels.len().max(1)
            };
            let found = (share(|byte| *byte > 200), share(|byte| *byte < 80));
            if found.0 > 700 && found.1 > 5 {
                break;
            }
            assert!(began.elapsed() < Duration::from_secs(60), "{found:?}");
            thread::sleep(Duration::from_millis(200));
        }
    }
}
