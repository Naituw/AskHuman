//! HTML over the broker. The Mac describes content-defined blocks, then compresses
//! only requested ranges. It keeps no file or transfer state between windows.
use super::{crypto, envelope, wire, Actor, AssetPart, Msg};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;

const TARGET: usize = 16 * 1024;
const MIN: usize = TARGET / 4;
const MAX: usize = TARGET * 4;
const WINDOW: usize = wire::MAX_ASSET_CHUNKS_PER_GET * wire::ASSET_CHUNK_BYTES;

static GEAR: LazyLock<[u64; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| u64::from_le_bytes(Sha256::digest([i as u8])[..8].try_into().unwrap()))
});

/// One record is a big-endian length and the raw SHA-256 of that block. At most
/// 2,560 records fit in a 10 MiB file, so the manifest always fits in one blob.
fn manifest(data: &[u8]) -> Vec<u8> {
    let mut map = Vec::new();
    let mut start = 0;
    let mut fingerprint = 0u64;
    for (i, &byte) in data.iter().enumerate() {
        fingerprint = fingerprint
            .wrapping_mul(2)
            .wrapping_add(GEAR[byte as usize]);
        let end = i + 1;
        let len = end - start;
        if end != data.len() && len < MAX && (len < MIN || fingerprint & (TARGET as u64 - 1) != 0) {
            continue;
        }
        map.extend((len as u32).to_be_bytes());
        map.extend(Sha256::digest(&data[start..end]));
        start = end;
    }
    map
}

struct Window {
    bytes: Vec<u8>,
    deflated: bool,
    sha256: Option<String>,
}

fn prepare(path: &Path, ranges: &[wire::HtmlRange]) -> Result<Window, &'static str> {
    let mut file = std::fs::File::open(path).map_err(|_| "notFound")?;
    let size = file.metadata().map_err(|_| "notFound")?.len();
    if size > wire::MAX_ASSET_BYTES {
        return Err("tooLarge");
    }
    if ranges.is_empty() {
        if size == 0 {
            return Err("changed");
        }
        let mut data = vec![0; size as usize];
        file.read_exact(&mut data).map_err(|_| "changed")?;
        return Ok(Window {
            bytes: manifest(&data),
            deflated: false,
            sha256: Some(crypto::sha256_hex(&data)),
        });
    }

    let mut raw = Vec::new();
    let mut offset = 0;
    for range in ranges {
        let start = u64::from(range.start);
        let end = start + u64::from(range.size);
        if start < offset || range.size == 0 || raw.len() + range.size as usize > WINDOW {
            return Err("invalid");
        }
        if end > size {
            return Err("changed");
        }
        if start != offset {
            file.seek(SeekFrom::Start(start)).map_err(|_| "notFound")?;
        }
        let pos = raw.len();
        raw.resize(pos + range.size as usize, 0);
        file.read_exact(&mut raw[pos..]).map_err(|_| "changed")?;
        offset = end;
    }
    let compressed = envelope::compress(&raw);
    let deflated = compressed.len() < raw.len();
    Ok(Window {
        bytes: if deflated { compressed } else { raw },
        deflated,
        sha256: None,
    })
}

impl Actor {
    pub(super) fn on_html_get(&mut self, phone: &str, get: wire::HtmlGet, wire_len: usize) {
        if self.direct_sender(phone).is_some()
            || !self.phone_takes_binary(phone)
            || self.mac_receiver(phone).is_some()
        {
            return;
        }
        let error = |actor: &mut Self, phone: &str, reason: &str| {
            actor.send(
                phone,
                &wire::AssetError {
                    asset_id: get.asset_id.clone(),
                    reason: reason.into(),
                },
            );
        };
        let Some(source) = self.requests.find_asset(&get.asset_id, false) else {
            return error(self, phone, "notFound");
        };
        if source.mime != "text/html"
            || !crypto::is_valid_id(&get.ticket)
            || get.ranges.len() > WINDOW / MIN + 1
        {
            return error(self, phone, "invalid");
        }
        let path = source.path.clone();
        self.count_asset_get(AssetPart::GetRequest, wire_len);
        let phone = phone.to_owned();
        let ranges = get.ranges;
        self.spawn_then(
            async move {
                tokio::task::spawn_blocking(move || prepare(&path, &ranges))
                    .await
                    .unwrap()
            },
            move |actor, result| {
                if actor.direct_sender(&phone).is_some()
                    || !actor.phone_takes_binary(&phone)
                    || actor.requests.find_asset(&get.asset_id, false).is_none()
                {
                    return;
                }
                let window = match result {
                    Ok(value) => value,
                    Err(reason) => {
                        actor.send(
                            &phone,
                            &wire::AssetError {
                                asset_id: get.asset_id,
                                reason: reason.into(),
                            },
                        );
                        return;
                    }
                };
                let parts = window.bytes.chunks(wire::ASSET_CHUNK_BYTES);
                let total = parts.len() as u64;
                for (index, part) in parts.enumerate() {
                    let header = wire::HtmlChunk {
                        asset_id: get.asset_id.clone(),
                        ticket: get.ticket.clone(),
                        index: index as u64,
                        total,
                        deflated: window.deflated,
                        sha256: window.sha256.clone(),
                    };
                    actor.send_blob(
                        &phone,
                        wire::HtmlChunk::TYPE,
                        header.to_value(),
                        part,
                        Some(AssetPart::OriginalChunk),
                    );
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use std::collections::HashSet;

    fn sample() -> Vec<u8> {
        (0..32768u32)
            .flat_map(|i| Sha256::digest(i.to_le_bytes()))
            .collect()
    }

    #[test]
    fn a_prefix_edit_keeps_the_interior_blocks() {
        let original = sample();
        let map = manifest(&original);
        let mut offset = 0;
        let mut have = HashSet::new();
        for record in map.as_chunks::<36>().0 {
            let size = u32::from_be_bytes(record[..4].try_into().unwrap()) as usize;
            let end = offset + size;
            assert!(size <= MAX && (size >= MIN || end == original.len()));
            assert_eq!(record[4..], Sha256::digest(&original[offset..end])[..]);
            have.insert(&record[4..]);
            offset = end;
        }
        assert_eq!(offset, original.len());
        let edited = [b"new title".as_slice(), &original].concat();
        let reused = manifest(&edited)
            .as_chunks::<36>()
            .0
            .iter()
            .filter(|r| have.contains(&r[4..]))
            .count();
        assert!(reused >= have.len() - 2);
        assert!(
            manifest(&vec![0; wire::MAX_ASSET_BYTES as usize]).len() <= wire::ASSET_CHUNK_BYTES
        );
    }

    #[test]
    fn only_requested_ranges_are_joined_before_compression_and_only_if_smaller() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut data = sample();
        data.extend(vec![42; 131072]);
        std::fs::write(file.path(), &data).unwrap();
        let range = |start, size| wire::HtmlRange { start, size };
        let packed = prepare(file.path(), &[range(4, 1024), range(1048576, 65536)]).unwrap();
        assert!(packed.deflated);
        let mut decoded = Vec::new();
        DeflateDecoder::new(&packed.bytes[..])
            .read_to_end(&mut decoded)
            .unwrap();
        assert_eq!(decoded, [&data[4..1028], &data[1048576..1114112]].concat());
        let raw = prepare(file.path(), &[range(0, 1024)]).unwrap();
        assert!(!raw.deflated);
        assert_eq!(raw.bytes, data[..1024]);
        assert!(prepare(file.path(), &[range(0, 100), range(99, 2)]).is_err());
        assert!(prepare(file.path(), &[range(0, 0)]).is_err());
        assert!(prepare(file.path(), &[range(u32::MAX, 100)]).is_err());
        assert!(prepare(file.path(), &[range(0, WINDOW as u32 + 1)]).is_err());
    }
}
