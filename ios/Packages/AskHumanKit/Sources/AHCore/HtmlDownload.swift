import AHProtocol
import CryptoKit
import Foundation

/// The wire map is a list of [length:u32 BE, sha256:32]. Offsets follow from
/// the lengths. Only the Mac needs to implement the content-defined splitter.
struct HtmlBlock {
    let range: Range<Int>
    let hash: Data

    static func parse(_ map: Data) throws -> [Self] {
        guard !map.isEmpty, map.count.isMultiple(of: 36) else { throw EnvelopeError.malformed }
        var result: [Self] = []
        var offset = 0
        var rest = map[...]
        while !rest.isEmpty {
            let size = rest.prefix(4).reduce(0) { $0 << 8 | Int($1) }
            guard size > 0, size <= 65536, size >= 4096 || rest.count == 36,
                  offset + size <= Wire.maxAssetBytes else { throw EnvelopeError.malformed }
            let hash = Data(rest.dropFirst(4).prefix(32))
            result.append(Self(range: offset..<(offset + size), hash: hash))
            offset += size
            rest = rest.dropFirst(36)
        }
        return result
    }
}

/// Keep just the maps of recent verified files for this Mac. The bytes themselves
/// stay in the normal attachment cache and may have been evicted independently.
struct HtmlBlockIndex {
    private struct Entry: Codable {
        let assetId: String
        let map: Data
    }

    let directory: URL
    let macId: String

    private var url: URL {
        directory.appendingPathComponent("html-index-" + Bytes.hex(Data(SHA256.hash(data: Data(macId.utf8)))))
    }

    private func entries() -> [Entry] {
        guard let data = try? Data(contentsOf: url) else { return [] }
        return (try? PropertyListDecoder().decode([Entry].self, from: data)) ?? []
    }

    func record(assetId: String, map: Data) {
        var recent = entries().filter { $0.assetId != assetId }
        recent.insert(Entry(assetId: assetId, map: map), at: 0)
        let data = try? PropertyListEncoder().encode(Array(recent.prefix(8)))
        try? data?.write(to: url, options: .atomic)
    }

    func reuse(_ blocks: [HtmlBlock]) -> [Data: Data] {
        var missing = Set(blocks.map(\.hash))
        var reused: [Data: Data] = [:]
        for entry in entries() {
            if missing.isEmpty { break }
            guard Bytes.isValidId(entry.assetId), let previous = try? HtmlBlock.parse(entry.map),
                  previous.contains(where: { missing.contains($0.hash) }),
                  let data = try? Data(contentsOf: directory.appendingPathComponent(entry.assetId), options: .mappedIfSafe),
                  data.count == previous.last?.range.upperBound else { continue }
            for block in previous where missing.contains(block.hash) {
                let part = data[block.range]
                if Data(SHA256.hash(data: part)) == block.hash {
                    reused[block.hash] = Data(part)
                    missing.remove(block.hash)
                }
            }
        }
        return reused
    }
}

/// Owned by one PhoneEngine download. A ticket identifies one window, so a delayed
/// packet cannot be mistaken for the reply to a later range request.
final class HtmlDownload {
    private(set) var ticket = ""
    private(set) var map = Data()
    private(set) var digest: String?
    private var blocks: [HtmlBlock] = []
    private var pieces: [Data: Data] = [:]
    private var pending: [HtmlBlock] = []
    private var parts: [UInt64: Data] = [:]
    private var first: HtmlChunk?

    func request(assetId: String) -> HtmlGet {
        ticket = Bytes.newId()
        first = nil
        parts.removeAll()
        pending.removeAll()
        var ranges: [HtmlRange] = []
        var seen = Set<Data>()
        var bytes = 0
        for block in blocks where pieces[block.hash] == nil && seen.insert(block.hash).inserted {
            let size = block.range.count
            if bytes + size > Wire.maxAssetChunksPerGet * Wire.assetChunkBytes { break }
            if let last = ranges.last, last.start + last.size == block.range.lowerBound {
                ranges[ranges.count - 1].size += size
            } else {
                ranges.append(HtmlRange(start: block.range.lowerBound, size: size))
            }
            bytes += size
            pending.append(block)
        }
        return HtmlGet(assetId: assetId, ticket: ticket, ranges: ranges)
    }

    enum Step {
        case waiting
        case more(Double)
        case complete(Data)
    }

    func receive(_ chunk: HtmlChunk, data: Data, index: HtmlBlockIndex) throws -> Step {
        if blocks.isEmpty {
            guard chunk.total == 1, chunk.index == 0, !chunk.deflated,
                  let hash = chunk.sha256, hash.utf8.count == 64 else { throw EnvelopeError.malformed }
            blocks = try HtmlBlock.parse(data)
            map = data
            digest = hash
            pieces = index.reuse(blocks)
        } else {
            guard chunk.total <= Wire.maxAssetChunksPerGet, chunk.index < chunk.total else { throw EnvelopeError.malformed }
            if let first {
                guard first.total == chunk.total, first.deflated == chunk.deflated else { throw EnvelopeError.malformed }
            } else { first = chunk }
            parts[chunk.index] = data
            guard parts.count == Int(chunk.total) else { return .waiting }
            var packet = Data()
            for i in 0..<chunk.total { packet.append(parts[i]!) }
            let size = pending.reduce(0) { $0 + $1.range.count }
            let raw = chunk.deflated ? try AHEnvelope.inflate(packet, limit: size) : packet
            guard raw.count == size else { throw EnvelopeError.malformed }
            var rest = raw[...]
            for block in pending {
                let part = rest.prefix(block.range.count)
                guard Data(SHA256.hash(data: part)) == block.hash else { throw EnvelopeError.malformed }
                pieces[block.hash] = Data(part)
                rest = rest.dropFirst(block.range.count)
            }
        }
        let size = blocks.last!.range.upperBound
        let received = blocks.reduce(0) { $0 + (pieces[$1.hash] == nil ? 0 : $1.range.count) }
        guard received == size else { return .more(Double(received) / Double(size)) }
        var file = Data(capacity: size)
        for block in blocks { file.append(pieces[block.hash]!) }
        return .complete(file)
    }
}
