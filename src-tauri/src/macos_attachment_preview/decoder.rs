use std::cell::RefCell;

unsafe extern "C" {
    fn ah_preview_decode_image(
        bytes: *const u8,
        length: usize,
        max_edge: i32,
        callback: extern "C" fn(*const u8, usize, u32, u32, i32),
    );
}
#[derive(Debug)]
pub enum DecodedImage {
    Png {
        bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
    Multipage {
        count: u32,
    },
}
thread_local! {
    static IMAGE_RESULT: RefCell<Option<Result<DecodedImage, &'static str>>> = const { RefCell::new(None) };
}

extern "C" fn image_result(bytes: *const u8, length: usize, width: u32, height: u32, status: i32) {
    let result = match status {
        0 if !bytes.is_null() && length <= crate::image_resource::IMAGE_BYTES => {
            // Swift owns this buffer until the callback returns. Copy only the bounded PNG.
            let bytes = unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec();
            Ok(DecodedImage::Png {
                bytes,
                width,
                height,
            })
        }
        2 => Ok(DecodedImage::Multipage { count: width }),
        3 => Err("limit"),
        4 => Err("unsupported"),
        _ => Err("imageFailed"),
    };
    IMAGE_RESULT.with(|r| *r.borrow_mut() = Some(result));
}
pub fn decode_image(bytes: &[u8]) -> Result<DecodedImage, &'static str> {
    decode_with_edge(bytes, 0)
}
pub fn decode_thumbnail(bytes: &[u8], max_edge: u32) -> Result<DecodedImage, &'static str> {
    decode_with_edge(bytes, max_edge.try_into().map_err(|_| "limit")?)
}
fn decode_with_edge(bytes: &[u8], max_edge: i32) -> Result<DecodedImage, &'static str> {
    unsafe {
        ah_preview_decode_image(bytes.as_ptr(), bytes.len(), max_edge, image_result);
    }
    IMAGE_RESULT.with(|r| r.borrow_mut().take().unwrap_or(Err("imageFailed")))
}
