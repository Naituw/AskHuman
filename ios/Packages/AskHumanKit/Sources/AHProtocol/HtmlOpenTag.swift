import Foundation

/// Finds where an HTML document's `<head>` or `<html>` tag ends, so the offline sandbox can inject
/// its policy and theme ahead of the author's markup.
///
/// This is a byte scan with the meaning of the pattern `/<name\b[^>]*>/i` the Mac sandbox uses.
/// The regular-expression search it replaces takes about 175 ms per scan on a 10 MiB document,
/// which is long enough to stall the main thread now that documents up to that size are shown.
public enum HtmlOpenTag {
    /// The index just past the `>` of the first `<name ...>` in `html` (name matched without regard
    /// to case, and only as a whole word), or nil when there is none.
    public static func end(of name: String, in html: String) -> String.Index? {
        // A native Swift string is already contiguous, so this costs nothing in practice.
        var scanned = html
        scanned.makeContiguousUTF8()
        let needle = Array(name.lowercased().utf8)
        let offset: Int? = scanned.utf8.withContiguousStorageIfAvailable { bytes -> Int? in
            let count = bytes.count
            var index = 0
            while index + needle.count < count {
                if bytes[index] == 0x3C, matches(bytes, at: index + 1, needle: needle, count: count) {
                    var close = index + 1 + needle.count
                    while close < count, bytes[close] != 0x3E { close += 1 }
                    // No `>` anywhere after this point means no later match can have one either.
                    return close < count ? close + 1 : nil
                }
                index += 1
            }
            return nil
        } ?? nil
        guard let offset else { return nil }
        return html.utf8.index(html.utf8.startIndex, offsetBy: offset)
    }

    private static func matches(_ bytes: UnsafeBufferPointer<UInt8>, at start: Int, needle: [UInt8], count: Int) -> Bool {
        for (position, expected) in needle.enumerated() {
            let byte = bytes[start + position]
            // ASCII letters differ between cases only in this bit.
            guard (byte >= 0x41 && byte <= 0x5A ? byte | 0x20 : byte) == expected else { return false }
        }
        let after = start + needle.count
        return after >= count || !isWordByte(bytes[after])
    }

    private static func isWordByte(_ byte: UInt8) -> Bool {
        (byte >= 0x30 && byte <= 0x39) || (byte >= 0x41 && byte <= 0x5A)
            || (byte >= 0x61 && byte <= 0x7A) || byte == 0x5F
    }
}
