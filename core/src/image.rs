//! Reading an image file that Markdown names: resolve the link to a path,
//! judge the file by its first bytes, and hand it back as a data URL.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

pub const NOT_AN_IMAGE: &str = "That file is not a PNG, JPEG, GIF or WebP image.";
pub const TOO_BIG: &str = "That image is larger than 10 MB.";
pub const OUTSIDE: &str = "That path is outside the session's folder.";
pub const NO_FOLDER: &str = "A relative image path needs the session's folder.";
pub const NETWORK: &str = "Maya does not open images from network paths.";
pub const NOT_MENTIONED: &str = "The session never showed that image.";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImageData {
    /// `data:<mime>;base64,<...>`
    pub url: String,
}

/// Decodes `%XX` escapes; an invalid escape stays as it is.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 3 <= b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// On Windows only a local drive is read: a UNC or device path would open a
/// network connection just by showing a reply.
#[cfg(windows)]
fn is_network(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    match path.components().next() {
        Some(Component::Prefix(p)) => !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        _ => false,
    }
}

#[cfg(not(windows))]
fn is_network(path: &Path) -> bool {
    use std::path::Component;
    // Automounted network roots: touching a path under them makes this
    // machine contact the host it names (macOS mounts /net/<host> on demand).
    // Compared without case: macOS's disk usually ignores it (`/NET/host`).
    const ROOTS: [&str; 3] = ["net", "network", "afs"];
    if !path.has_root() {
        return false;
    }
    // Resolve `.` and `..` by their text first, so `/tmp/../net/host` is caught;
    // `..` at the root stays at the root.
    let mut kept: Vec<&std::ffi::OsStr> = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => kept.push(name),
            Component::ParentDir => {
                kept.pop();
            }
            _ => {}
        }
    }
    kept.first().is_some_and(|name| ROOTS.iter().any(|r| name.as_encoded_bytes().eq_ignore_ascii_case(r.as_bytes())))
}

/// Turns the link text of a Markdown image into a file path. A relative path
/// is resolved in `folder` and must stay inside it once canonicalised.
pub fn resolve(link: &str, folder: Option<&Path>) -> Result<PathBuf, String> {
    let mut text = link.trim();
    if let Some(inner) = text.strip_prefix('<').and_then(|t| t.strip_suffix('>')) {
        text = inner.trim();
    }
    let decoded;
    if let Some(rest) = text.strip_prefix("file://") {
        decoded = percent_decode(rest);
        // `file:///C:/x.png` leaves `/C:/x.png`.
        let b = decoded.as_bytes();
        text = if b.len() > 2 && b[0] == b'/' && b[2] == b':' { &decoded[1..] } else { &decoded };
    } else {
        decoded = percent_decode(text);
        text = &decoded;
    }
    let expanded = crate::config::expand_home(text);
    if is_network(&expanded) {
        return Err(NETWORK.to_string());
    }
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    // A `..` is refused before the disk is touched: following it could leave
    // the folder, or reach a network root that mounts on access.
    if expanded.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(OUTSIDE.to_string());
    }
    let folder = folder.ok_or_else(|| NO_FOLDER.to_string())?;
    let root = folder.canonicalize().map_err(|_| NO_FOLDER.to_string())?;
    let joined = root.join(&expanded);
    match joined.canonicalize() {
        Ok(real) if real.starts_with(&root) => Ok(real),
        Ok(_) => Err(OUTSIDE.to_string()),
        // Not there (yet): `read` says it is missing.
        Err(_) => Ok(joined),
    }
}

fn mime_of(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Reads the image a link names. The kind comes from the first bytes, never
/// the name, and a file over `MAX_IMAGE_BYTES` is refused before it is read.
pub fn read(link: &str, folder: Option<&Path>) -> Result<ImageData, String> {
    let path = resolve(link, folder)?;
    let missing = || format!("No image at {}.", path.display());
    let meta = std::fs::metadata(&path).map_err(|_| missing())?;
    if !meta.is_file() {
        return Err(missing());
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(TOO_BIG.to_string());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(&path)
        .map_err(|_| missing())?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(TOO_BIG.to_string());
    }
    let mime = mime_of(&bytes[..bytes.len().min(12)]).ok_or_else(|| NOT_AN_IMAGE.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(ImageData { url: format!("data:{mime};base64,{b64}") })
}

/// True when `link` is not empty and some text holds it as a whole
/// target: bounded on each side by the text's end, whitespace, a bracket
/// or a quote, so `chart.png` is not named by `art.png` or `/bar.png` by `foo/bar.png`.
pub fn mentioned<'a>(texts: impl IntoIterator<Item = &'a str>, link: &str) -> bool {
    !link.is_empty() && texts.into_iter().any(|t| names(t, link))
}

fn names(text: &str, link: &str) -> bool {
    let edge = |c: char| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '"' | '\'');
    text.match_indices(link).any(|(i, m)| {
        let before = text[..i].chars().next_back().is_none_or(edge);
        let after = text[i + m.len()..].chars().next().is_none_or(edge);
        before && after
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: [u8; 12] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn mime(bytes: &[u8]) -> String {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "x.bin", bytes);
        let url = read(p.to_str().unwrap(), None).unwrap().url;
        url.split(';').next().unwrap().trim_start_matches("data:").to_string()
    }

    #[test]
    fn reads_a_png_as_a_data_url() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "a.png", &PNG);
        let img = read(p.to_str().unwrap(), None).unwrap();
        assert!(img.url.starts_with("data:image/png;base64,"));
        let b64 = img.url.trim_start_matches("data:image/png;base64,");
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(b64).unwrap(), PNG);
    }

    #[test]
    fn sniffs_jpeg_gif_webp() {
        assert_eq!(mime(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), "image/jpeg");
        assert_eq!(mime(b"GIF87a\x01\x00"), "image/gif");
        assert_eq!(mime(b"GIF89a\x01\x00"), "image/gif");
        assert_eq!(mime(b"RIFF\x10\x00\x00\x00WEBPVP8 "), "image/webp");
    }

    #[test]
    fn a_png_name_on_text_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "key.png", b"-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n");
        assert_eq!(read(p.to_str().unwrap(), None), Err(NOT_AN_IMAGE.to_string()));
    }

    #[test]
    fn an_svg_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "a.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>");
        assert_eq!(read(p.to_str().unwrap(), None), Err(NOT_AN_IMAGE.to_string()));
    }

    #[test]
    fn too_big_is_refused_before_reading() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "big.png", &PNG);
        let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_len(MAX_IMAGE_BYTES + 1).unwrap();
        assert_eq!(read(p.to_str().unwrap(), None), Err(TOO_BIG.to_string()));
    }

    #[test]
    fn a_missing_file_says_where() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("none.png");
        let e = read(p.to_str().unwrap(), None).unwrap_err();
        assert!(e.starts_with("No image at "), "{e}");
    }

    #[test]
    fn relative_resolves_in_the_folder() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "out/chart.png", &PNG);
        let got = resolve("out/chart.png", Some(d.path())).unwrap();
        assert_eq!(got, p.canonicalize().unwrap());
    }

    #[test]
    fn relative_escape_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        write(d.path(), "x.png", &PNG);
        assert_eq!(resolve("../x.png", Some(&sub)), Err(OUTSIDE.to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_folder_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.png", &PNG);
        std::os::unix::fs::symlink(outside.path().join("secret.png"), d.path().join("link.png")).unwrap();
        assert_eq!(resolve("link.png", Some(d.path())), Err(OUTSIDE.to_string()));
    }

    #[test]
    fn relative_without_folder_is_refused() {
        assert_eq!(resolve("a.png", None), Err(NO_FOLDER.to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn file_url_and_home_resolve() {
        assert_eq!(resolve("file:///tmp/a.png", None).unwrap(), PathBuf::from("/tmp/a.png"));
        assert_eq!(resolve("~/a.png", None).unwrap(), crate::config::expand_home("~/a.png"));
    }

    #[test]
    fn angle_brackets_and_percent_escapes() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "my chart.png", &PNG);
        let want = p.canonicalize().unwrap();
        assert_eq!(resolve("<my chart.png>", Some(d.path())).unwrap(), want);
        assert_eq!(resolve("my%20chart.png", Some(d.path())).unwrap(), want);
    }

    #[cfg(windows)]
    #[test]
    fn network_paths_are_refused() {
        for link in [r"\\host\share\a.png", "//host/share/a.png", "file:////host/share/a.png", r"\\?\UNC\host\share\a.png"] {
            assert_eq!(resolve(link, None), Err(NETWORK.to_string()), "{link}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn automounted_network_roots_are_refused() {
        for link in ["/net/host/share/a.png", "//net/host/a.png", "/../net/host/a.png", "/tmp/../net/host/a.png", "/./tmp/x/../../NET/host/a.png", "/NET/host/a.png", "/Network/Servers/host/a.png", "/afs/cell/a.png", "file:///net/host/a.png", "~/../../net/host/a.png"] {
            assert_eq!(resolve(link, None), Err(NETWORK.to_string()), "{link}");
        }
        assert_eq!(resolve("/tmp/net/a.png", None), Ok(PathBuf::from("/tmp/net/a.png")), "only the root counts");
    }

    #[test]
    fn mentioned_needs_the_exact_link() {
        assert!(mentioned(["see ![c](/tmp/c.png)"], "/tmp/c.png"));
        assert!(!mentioned(["see ![c](/tmp/c.png)"], "/tmp/d.png"));
        assert!(!mentioned(["see ![c](/tmp/c.png)"], ""));
        assert!(!mentioned(["![c](chart.png)"], "art.png"), "a part of a name is not the name");
        assert!(!mentioned(["![c](foo/bar.png)"], "/bar.png"));
        assert!(mentioned(["![c](chart.png \"t\")"], "chart.png"));
        assert!(mentioned(["![c](<my chart.png>)"], "my chart.png"));
        assert!(mentioned(["chart.png"], "chart.png"));
    }
}
