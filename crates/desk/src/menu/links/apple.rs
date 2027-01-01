//! Ask the local workspace for handlers without launching any of them.
//! A copied file is a file URL, never a string masquerading as a file.
use super::platform::Handler;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardWriting, NSWorkspace};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};
use std::io;
use std::path::Path;

pub(super) fn apps(path: Option<&Path>) -> io::Result<Vec<Handler>> {
    objc2::rc::autoreleasepool(|_| {
        let url = match path {
            Some(path) => NSURL::from_file_path(path),
            None => NSURL::URLWithString(&NSString::from_str("https://example.org/")),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        let workspace = NSWorkspace::sharedWorkspace();
        let first = workspace
            .URLForApplicationToOpenURL(&url)
            .and_then(|u| u.to_file_path());
        let mut out = vec![];
        for url in workspace.URLsForApplicationsToOpenURL(&url).iter() {
            if let Some(path) = url.to_file_path()
                && let Some(name) = path.file_stem().and_then(|s| s.to_str())
                && !name.is_empty()
            {
                let default = Some(&path) == first.as_ref();
                out.push(Handler {
                    name: name.into(),
                    path,
                    default,
                });
            }
        }
        Ok(out)
    })
}

pub(super) fn file(path: &Path) -> io::Result<()> {
    objc2::rc::autoreleasepool(|_| write(&NSPasteboard::generalPasteboard(), path))
}

pub(super) fn pixels(png: &[u8]) -> io::Result<()> {
    objc2::rc::autoreleasepool(|_| write_png(&NSPasteboard::generalPasteboard(), png))
}

fn write_png(board: &NSPasteboard, png: &[u8]) -> io::Result<()> {
    let data = NSData::with_bytes(png);
    board.clearContents();
    // SAFETY: this constant is a system-provided pasteboard type.
    if board.setData_forType(Some(&data), unsafe { objc2_app_kit::NSPasteboardTypePNG }) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn write(board: &NSPasteboard, path: &Path) -> io::Result<()> {
    let url = NSURL::from_file_path(path).ok_or(io::ErrorKind::InvalidInput)?;
    let url = ProtocolObject::<dyn NSPasteboardWriting>::from_retained(url);
    let list = NSArray::from_retained_slice(&[url]);
    board.clearContents();
    if board.writeObjects(&list) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::NSPasteboardTypeFileURL;
    #[test]
    #[ignore = "queries local Launch Services registrations in a desktop session"]
    fn the_registered_browser_is_offered_without_opening_it() {
        let all = super::super::platform::handlers(None).unwrap();
        assert!(
            all.first()
                .is_some_and(|app| app.default && app.path.is_dir())
        );
        let shop = tempfile::tempdir().unwrap();
        let file = shop.path().join("shop.html");
        std::fs::write(&file, "<p>Shop</p>").unwrap();
        assert!(
            super::super::platform::handlers(Some(&file))
                .unwrap()
                .iter()
                .any(|a| a.default)
        );
    }

    #[test]
    fn copy_files_and_folders_on_a_private_pasteboard() {
        let dir = tempfile::tempdir().unwrap();
        let name = dir.path().join("shop's price #1%.txt");
        std::fs::write(&name, "one").unwrap();
        objc2::rc::autoreleasepool(|_| {
            let board = NSPasteboard::pasteboardWithUniqueName();
            for path in [name.as_path(), dir.path()] {
                write(&board, path).unwrap();
                // SAFETY: this constant is a system-provided pasteboard type.
                let value = board
                    .stringForType(unsafe { NSPasteboardTypeFileURL })
                    .unwrap();
                let url = NSURL::URLWithString(&value).unwrap();
                assert_eq!(url.to_file_path().as_deref(), Some(path));
            }
            let rgba = image::RgbaImage::from_pixel(42, 17, image::Rgba([6u8, 9, 5, 37]));
            let mut out = io::Cursor::new(Vec::new());
            rgba.write_to(&mut out, image::ImageFormat::Png).unwrap();
            write_png(&board, out.get_ref()).unwrap();
            // SAFETY: these are system-provided pasteboard types.
            let (png, file_url) =
                unsafe { (objc2_app_kit::NSPasteboardTypePNG, NSPasteboardTypeFileURL) };
            let data = board.dataForType(png).unwrap().to_vec();
            assert_eq!(rgba, image::load_from_memory(&data).unwrap().to_rgba8());
            assert!(board.dataForType(file_url).is_none());
            // SAFETY: this is our unique pasteboard. NSPasteboard's
            // releaseGlobally has no arguments or return value.
            unsafe {
                let _: () = objc2::msg_send![&*board, releaseGlobally];
            }
        });
    }
}
