use std::path::Path;

pub(crate) fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub(crate) fn is_image_extension(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "svg"
            | "ico"
            | "tga"
            | "pnm"
            | "ppm"
            | "pgm"
            | "pbm"
            | "pam"
    ) || (cfg!(target_os = "macos") && is_system_image_extension(ext))
}
pub(crate) fn is_system_image_extension(ext: &str) -> bool {
    matches!(
        ext,
        "icns"
            | "cur"
            | "tif"
            | "tiff"
            | "heic"
            | "heif"
            | "avif"
            | "jp2"
            | "j2k"
            | "jpf"
            | "jpx"
            | "psd"
            | "exr"
            | "jxl"
            | "hdr"
            | "sgi"
            | "dds"
            | "ktx"
            | "pict"
            | "pct"
            | "raw"
            | "dng"
            | "cr2"
            | "cr3"
            | "crw"
            | "nef"
            | "nrw"
            | "arw"
            | "srf"
            | "sr2"
            | "orf"
            | "rw2"
            | "raf"
            | "pef"
            | "srw"
            | "3fr"
            | "fff"
            | "iiq"
            | "mos"
            | "kdc"
            | "dcr"
            | "mrw"
    )
}
