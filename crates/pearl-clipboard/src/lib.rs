//! clipboard --- the system clipboard in both directions, on three platforms.
//!
//! A terminal hands a program text through bracketed paste and never pixels;
//! an OSC 52 write has no readback. The clipboard a human actually uses lives
//! outside the terminal, and reaching it means asking the operating system.
//! This crate owns that one question in both directions: read words or a
//! picture off the clipboard, and put words back (ADR 108, ADR 110).
//!
//! A surface injects the implementation, so a story hands fixed bytes and no
//! test touches a real clipboard. Nothing here knows a row, a provider or a
//! queue, and the picture flavour is a clipboard-local enum rather than an
//! image-processing dependency.

use std::sync::Arc;

/// Ten megabytes of clipboard bytes, the same human guard a pasted path gets.
pub const MAX_CLIPBOARD_BYTES: usize = 10 * 1024 * 1024;

/// The picture flavours the clipboard understands. Kept local so this crate
/// does not pull an image decoder into a text-only host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClipboardMime {
    Png,
    Jpeg,
    WebP,
    Gif,
}

impl ClipboardMime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::WebP => "image/webp",
            Self::Gif => "image/gif",
        }
    }
}

/// A picture flavour in the order the platform commands try it. PNG first
/// because screenshots land there; the rest are the formats `pearl-image`
/// already accepts from a path, so clipboard pixels behave like pasted ones.
#[allow(dead_code)] // each platform reads a different field of the same table
struct PictureTarget {
    mime: ClipboardMime,
    target: &'static str,
    apple_tag: &'static str,
}

#[allow(dead_code)] // each platform reads a different field of the same table
const PICTURE_TARGETS: &[PictureTarget] = &[
    PictureTarget {
        mime: ClipboardMime::Png,
        target: "image/png",
        apple_tag: "PNGf",
    },
    PictureTarget {
        mime: ClipboardMime::Jpeg,
        target: "image/jpeg",
        apple_tag: "JPEG",
    },
    PictureTarget {
        mime: ClipboardMime::WebP,
        target: "image/webp",
        apple_tag: "WEBP",
    },
    PictureTarget {
        mime: ClipboardMime::Gif,
        target: "image/gif",
        apple_tag: "GIFf",
    },
];

/// The bytes the system clipboard offered, and the type they are. There is no
/// path: the clipboard has no stable file, so the surface copies these bytes
/// into its own scratch before the row keeps them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardPicture {
    pub bytes: Vec<u8>,
    pub mime: ClipboardMime,
}

impl ClipboardPicture {
    pub fn png(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: bytes.into(),
            mime: ClipboardMime::Png,
        }
    }

    /// The stable name the row shows. The synthetic extension is what lets
    /// `ImageRef::new` name the MIME without inventing a second path parser.
    pub fn name(&self) -> &'static str {
        match self.mime {
            ClipboardMime::Png => "clipboard.png",
            ClipboardMime::Jpeg => "clipboard.jpg",
            ClipboardMime::WebP => "clipboard.webp",
            ClipboardMime::Gif => "clipboard.gif",
        }
    }
}

/// The three things the surface can ask of a clipboard. Kept as one trait so
/// a story can answer all three with fixed values, and so the surface never
/// learns which platform command answers them.
pub trait Clipboard: Send + Sync + 'static {
    /// The picture on the clipboard, if there is one. A clipboard holding
    /// only words, or a missing platform tool, gives `None`.
    fn read_picture(&self) -> Option<ClipboardPicture>;

    /// The words on the clipboard, if there are any. A picture-only clipboard
    /// gives `None`, so words and pixels never compete for the same paste.
    fn read_text(&self) -> Option<String>;

    /// Put words onto the clipboard. Used to mirror an internal yank out so
    /// the editor register and the system clipboard are one pool. Returns
    /// whether the platform accepted the write.
    fn write_text(&self, words: &str) -> bool;
}

/// The real clipboard: ask the platform. Each direction is a separate command
/// because reading pixels and reading words are different flavours on every
/// OS, and writing has no readback at all.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClipboard;

impl Clipboard for SystemClipboard {
    fn read_picture(&self) -> Option<ClipboardPicture> {
        #[cfg(target_os = "macos")]
        let ask = || {
            // AppleScript prints `«data PNGf<hex>»` (or the matching tag for
            // another flavour), not raw bytes. Try each tag in order; a
            // clipboard holding text yields none of them.
            PICTURE_TARGETS.iter().find_map(|kind| {
                let script = format!("the clipboard as «class {}»", kind.apple_tag);
                read("osascript", &["-e", script.as_str()], None)
                    .and_then(|raw| decode_applescript_data(&raw, kind.apple_tag))
                    .map(|bytes| ClipboardPicture {
                        bytes,
                        mime: kind.mime,
                    })
            })
        };
        #[cfg(target_os = "windows")]
        let ask = || {
            // GetImage hands back pixels, not a flavour; saving as PNG gives
            // the same bytes PEARL gets from a pasted screenshot path.
            read(
                "powershell",
                &[
                    "-NoProfile",
                    "-Command",
                    "Add-Type -AssemblyName System.Windows.Forms; \
                     $img = [System.Windows.Forms.Clipboard]::GetImage(); \
                     if ($img -ne $null) { \
                       $ms = New-Object System.IO.MemoryStream; \
                       $img.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png); \
                       [Console]::OpenStandardOutput().Write($ms.ToArray(), 0, $ms.Length) \
                     }",
                ],
                None,
            )
            .map(ClipboardPicture::png)
        };
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let ask = || {
            // X11 first, then a Wayland portal. A machine with neither gives
            // nothing, which the surface says instead of pretending a
            // picture arrived.
            PICTURE_TARGETS.iter().find_map(|kind| {
                read(
                    "xclip",
                    &["-selection", "clipboard", "-t", kind.target, "-o"],
                    None,
                )
                .or_else(|| read("wl-paste", &["--type", kind.target], None))
                .map(|bytes| ClipboardPicture {
                    bytes,
                    mime: kind.mime,
                })
            })
        };

        ask()
    }

    fn read_text(&self) -> Option<String> {
        #[cfg(target_os = "macos")]
        let ask = || read("pbpaste", &[], None);
        #[cfg(target_os = "windows")]
        let ask = || win::read_text();
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let ask = || {
            read("xclip", &["-selection", "clipboard", "-o"], None)
                .or_else(|| read("wl-paste", &[], None))
        };

        ask().and_then(words)
    }

    fn write_text(&self, words: &str) -> bool {
        #[cfg(target_os = "macos")]
        let ask = || run("pbcopy", &[], Some(words.as_bytes()));
        #[cfg(target_os = "windows")]
        let ask = || win::write_text(words).then(Vec::<u8>::new);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let ask = || {
            run(
                "xclip",
                &["-selection", "clipboard"],
                Some(words.as_bytes()),
            )
            .or_else(|| run("wl-copy", &[], Some(words.as_bytes())))
        };

        ask().is_some()
    }
}

/// The Windows clipboard through its own API.
///
/// The words used to be fetched by starting `powershell` on every paste:
/// hundreds of milliseconds of cold start for one `Get-Clipboard -Raw` on
/// a key that must feel instant, and a round trip through a console code
/// page that could hand back mojibake. The clipboard is a Win32 object, so
/// this asks the operating system directly.
///
/// The text is UTF-16 on the clipboard and folded to LF here: a Windows
/// clipboard holds CRLF, and a paste into a draft that stripped nothing
/// would leave a carriage return on every line the row then echoed.
#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

    /// One attempt at the clipboard. Another process may hold it open for a
    /// few milliseconds while it copies, so a single refusal is retried a
    /// handful of times before the clipboard is called empty.
    fn open() -> bool {
        for _ in 0..10 {
            // SAFETY: the clipboard is opened for this thread and closed by
            // the caller; a null owner window asks for the whole clipboard.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    /// The words the clipboard holds, or `None` when it holds none or another
    /// program will not let go of it.
    pub fn read_text() -> Option<Vec<u8>> {
        if !open() {
            return None;
        }
        // SAFETY: read under the open clipboard and copied out before the
        // handle is closed, so the clipboard's own bytes are never kept.
        let bytes = unsafe {
            let handle: HANDLE = GetClipboardData(CF_UNICODETEXT as u32);
            if handle.is_null() {
                None
            } else {
                let pointer = GlobalLock(handle) as *const u16;
                if pointer.is_null() {
                    None
                } else {
                    let units = GlobalSize(handle) / size_of::<u16>();
                    let slice = std::slice::from_raw_parts(pointer, units);
                    let end = slice.iter().position(|&unit| unit == 0).unwrap_or(units);
                    let words = String::from_utf16_lossy(&slice[..end]);
                    GlobalUnlock(handle);
                    Some(fold_breaks(&words).into_bytes())
                }
            }
        };
        // SAFETY: closes the clipboard this call opened.
        unsafe { CloseClipboard() };
        bytes.filter(|bytes| !bytes.is_empty())
    }

    /// A Windows clipboard holds CRLF; a draft takes LF. Folding here is what
    /// keeps a pasted line from carrying a carriage return the row would echo.
    pub(super) fn fold_breaks(text: &str) -> String {
        text.replace("\r\n", "\n")
    }

    /// Put words onto the clipboard. The system takes ownership of the
    /// allocated block, so it is freed only when the clipboard refuses it.
    pub fn write_text(words: &str) -> bool {
        let wide: Vec<u16> = words.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * size_of::<u16>();
        // SAFETY: a moveable block is what SetClipboardData requires; it is
        // handed to the system below and freed only on a refusal.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if handle.is_null() {
                return false;
            }
            let pointer = GlobalLock(handle) as *mut u16;
            if pointer.is_null() {
                GlobalFree(handle);
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), pointer, wide.len());
            GlobalUnlock(handle);
            if !open() {
                GlobalFree(handle);
                return false;
            }
            EmptyClipboard();
            let stored = SetClipboardData(CF_UNICODETEXT as u32, handle);
            CloseClipboard();
            if stored.is_null() {
                GlobalFree(handle);
                return false;
            }
            true
        }
    }
}

/// A handle the surface holds. Injected so a story installs a fake and never
/// forks a platform command.
pub type AnyClipboard = Arc<dyn Clipboard>;

/// The escape that asks the terminal to put text on the system clipboard.
/// `c` names the clipboard selection; the text is base64 because a raw answer
/// may hold bytes that mean something else to the terminal.
pub fn osc52(text: &str) -> String {
    format!("\u{1b}]52;c;{}\u{7}", base64(text.as_bytes()))
}

/// Base64, shared by a host writing OSC 52 and by any caller that needs the
/// same alphabet; kept dependency-free.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0] as u32;
        let b = *chunk.get(1).unwrap_or(&0) as u32;
        let c = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (a << 16) | (b << 8) | c;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Run a platform command. Exit status is the answer; stdout is returned only
/// because readers need it. A successful write has no stdout at all, so
/// callers that need bytes ask [`read`] instead of treating silence as
/// failure. stderr is dropped: a tool that cannot reach the clipboard is the
/// same answer to the human as an empty one, and neither should paint the
/// draft with a shell error.
fn run(program: &str, args: &[&str], stdin: Option<&[u8]>) -> Option<Vec<u8>> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new(program)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // A tool that exits before reading everything closes the pipe; that
        // is not a failed clipboard write. `true` does it on CI, and a sink
        // that took what it needed can do it anywhere. The child's exit
        // status below is the authority on whether the command worked.
        let _ = pipe.write_all(bytes);
    }
    let output = child.wait_with_output().ok()?;
    output.status.success().then_some(output.stdout)
}

/// A reader must actually produce bytes. An empty clipboard and a missing
/// tool look the same to the surface, and neither is worth a notice.
fn read(program: &str, args: &[&str], stdin: Option<&[u8]>) -> Option<Vec<u8>> {
    let bytes = run(program, args, stdin)?;
    (!bytes.is_empty()).then_some(bytes)
}

/// The clipboard's text, exactly as the platform gave it. A trailing break
/// carries vim's linewise meaning, and a run of spaces is still something the
/// human copied: neither may be trimmed away here.
fn words(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(bytes).ok()?;
    (!text.is_empty()).then_some(text)
}

/// AppleScript writes a picture as `«data <tag><hex bytes>»`. Decode whichever
/// tag matched; a clipboard holding text yields none of them and gives nothing.
#[cfg(target_os = "macos")]
fn decode_applescript_data(raw: &[u8], tag: &str) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(raw).ok()?.trim();
    let prefix = format!("«data {tag}");
    let hex = text.strip_prefix(&prefix)?.strip_suffix('»')?;
    if hex.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    let hex = hex.as_bytes();
    for pair in hex.chunks(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        bytes.push((hi * 16 + lo) as u8);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn given_applescript_wrappers_when_decoded_then_the_picture_bytes_come_back() {
        for (tag, bytes) in [
            ("PNGf", b"\x89PNG\r\n\x1a\nbody".to_vec()),
            ("JPEG", b"\xff\xd8\xff\xe0body".to_vec()),
        ] {
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            let wrapped = format!("«data {tag}{hex}»\n");
            assert_eq!(
                super::decode_applescript_data(wrapped.as_bytes(), tag).unwrap(),
                bytes
            );
        }
        assert!(super::decode_applescript_data("«data PNGf0»".as_bytes(), "PNGf").is_none());
    }

    #[test]
    fn given_every_picture_target_when_named_then_the_name_matches_the_mime() {
        for target in super::PICTURE_TARGETS {
            let picture = super::ClipboardPicture {
                bytes: Vec::new(),
                mime: target.mime,
            };
            assert_eq!(
                picture.name().split('.').next_back().unwrap(),
                match target.mime {
                    ClipboardMime::Png => "png",
                    ClipboardMime::Jpeg => "jpg",
                    ClipboardMime::WebP => "webp",
                    ClipboardMime::Gif => "gif",
                }
            );
        }
    }

    #[test]
    fn given_a_silent_successful_write_when_the_command_runs_then_it_succeeds() {
        // pbcopy, xclip, wl-copy and Set-Clipboard all succeed with no stdout.
        // Treating that as failure would make every mirrored yank a no-op.
        #[cfg(unix)]
        let outcome = super::run("true", &[], Some(b"words"));
        #[cfg(windows)]
        let outcome = super::run("cmd", &["/C", "exit", "0"], Some(b"words"));
        assert_eq!(outcome, Some(Vec::new()));
    }

    #[test]
    fn given_words_with_a_trailing_break_when_read_then_the_break_survives() {
        assert_eq!(
            super::words(b"one\ntwo\n".to_vec()).as_deref(),
            Some("one\ntwo\n")
        );
        assert_eq!(super::words(b"   ".to_vec()).as_deref(), Some("   "));
        assert_eq!(super::words(Vec::new()), None);
    }

    #[cfg(windows)]
    #[test]
    fn given_a_clipboard_holding_crlf_when_folded_then_every_line_is_a_line_feed() {
        assert_eq!(super::win::fold_breaks("one\r\ntwo\r\n"), "one\ntwo\n");
        assert_eq!(super::win::fold_breaks("one\ntwo"), "one\ntwo");
    }

    #[test]
    fn given_words_when_the_osc52_escape_is_written_then_the_selection_is_base64() {
        assert_eq!(super::osc52("hi"), "\u{1b}]52;c;aGk=\u{7}");
    }

    #[test]
    fn given_each_type_when_the_name_is_asked_then_the_extension_matches_the_mime() {
        assert_eq!(ClipboardPicture::png(b"x").name(), "clipboard.png");
        assert_eq!(
            ClipboardPicture {
                bytes: vec![],
                mime: ClipboardMime::Jpeg
            }
            .name(),
            "clipboard.jpg"
        );
    }
}
