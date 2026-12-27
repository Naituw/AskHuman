package com.naituw.humaninloop.android.platform

import org.junit.Assert.assertEquals
import org.junit.Test
import java.nio.ByteBuffer

class ImageMimeTest {
    private val fallback = "application/octet-stream"

    @Test
    fun rasterSignaturesOverrideTheDeclaredType() {
        val png = byteArrayOf(0x89.toByte(), 0x50, 0x4e, 0x47, 13, 10, 26, 10)
        val jpeg = byteArrayOf(0xff.toByte(), 0xd8.toByte(), 0xff.toByte())
        assertEquals("image/png", sniffImageMime(png, "image/jpeg"))
        assertEquals("image/jpeg", sniffImageMime(jpeg, "image/avif"))
        for (header in listOf("GIF87a", "GIF89a")) {
            assertEquals("image/gif", sniffImageMime(header.encodeToByteArray(), fallback))
        }
        assertEquals("image/webp", sniffImageMime("RIFF1234WEBP".encodeToByteArray(), fallback))
        assertEquals(fallback, sniffImageMime("RIFF1234WAVE".encodeToByteArray(), fallback))
        assertEquals(fallback, sniffImageMime(png.copyOf(7), fallback))
        assertEquals(fallback, sniffImageMime(jpeg.copyOf(2), fallback))
    }

    private fun ftyp(major: String, compatible: String = "", size: Int = 16 + compatible.length): ByteArray =
        ByteBuffer.allocate(16 + compatible.length)
            .putInt(size).put("ftyp".encodeToByteArray()).put(major.encodeToByteArray())
            .putInt(0).put(compatible.encodeToByteArray()).array()

    @Test
    fun avifCanBeTheMajorBrandOrOverrideGenericHeif() {
        for (brand in listOf("avif", "avis", "MA1A", "MA1B")) {
            assertEquals("image/avif", sniffImageMime(ftyp(brand), "image/jpeg"))
            assertEquals("image/avif", sniffImageMime(ftyp("mif1", "miaf$brand"), "image/heic"))
        }
        assertEquals("image/avif", sniffImageMime(ftyp("msf1", "avis", size = 0), fallback))
        val extendedAvif = ByteBuffer.allocate(28)
            .putInt(1).put("ftyp".encodeToByteArray()).putLong(28L)
            .put("mif1".encodeToByteArray()).putInt(0).put("avif".encodeToByteArray()).array()
        assertEquals("image/avif", sniffImageMime(extendedAvif, fallback))
        val extendedHeic = ByteBuffer.allocate(28)
            .putInt(1).put("ftyp".encodeToByteArray()).putLong(28L)
            .put("heic".encodeToByteArray()).putInt(0).put("mif1".encodeToByteArray()).array()
        assertEquals("image/heic", sniffImageMime(extendedHeic, fallback))
    }

    @Test
    fun heicIncludesGenericHeifAndCompatibleBrands() {
        for (brand in listOf("heic", "heix", "hevc", "hevx", "heim", "heis", "mif1", "msf1")) {
            assertEquals("image/heic", sniffImageMime(ftyp(brand), fallback))
            assertEquals("image/heic", sniffImageMime(ftyp("isom", brand), fallback))
        }
    }

    @Test
    fun onlyCompleteBrandsWithinTheFileTypeBoxCount() {
        assertEquals(fallback, sniffImageMime(ftyp("isom", "avif", size = 16), fallback))
        assertEquals("image/heic", sniffImageMime(ftyp("mif1", "avif", size = 19), fallback))
        assertEquals("image/avif", sniffImageMime(ftyp("avif").copyOf(12), fallback))
        assertEquals(fallback, sniffImageMime(ftyp("isom", "avi", size = 100), fallback))
        val minorVersion = ftyp("isom")
        "avif".encodeToByteArray().copyInto(minorVersion, destinationOffset = 12)
        assertEquals(fallback, sniffImageMime(minorVersion, fallback))
    }

    @Test
    fun svgMustStartTheDocumentOrFollowAnXmlDeclarationWithinThePrefix() {
        assertEquals("image/svg+xml", sniffImageMime(" \n\t<svg/>".encodeToByteArray(), fallback))
        val xml = "<?xml version=\"1.0\"?>\n"
        assertEquals("image/svg+xml", sniffImageMime("  $xml<svg width=\"12\"/>".encodeToByteArray(), fallback))
        assertEquals(fallback, sniffImageMime((xml.padEnd(512) + "<svg/>").encodeToByteArray(), fallback))
        assertEquals(fallback, sniffImageMime("<html><svg/></html>".encodeToByteArray(), fallback))
    }

    @Test
    fun shortAndUnknownDataKeepTheFallback() {
        val avif = ftyp("avif")
        for (size in 0..11) assertEquals(fallback, sniffImageMime(avif.copyOf(size), fallback))
        assertEquals("text/plain", sniffImageMime("hello".encodeToByteArray(), "text/plain"))
        assertEquals("application/pdf", sniffImageMime("%PDF-1.7".encodeToByteArray(), "application/pdf"))
    }

    @Test
    fun extensionsAndDisplayLabelsMatchTheDetectedFormat() {
        for ((mime, extension, label) in listOf(
            Triple("image/avif", "avif", "AVIF"),
            Triple("image/heic", "heic", "HEIC"),
            Triple("image/png", "png", "PNG"),
            Triple("image/jpeg", "jpg", "JPEG"),
            Triple("image/webp", "webp", "WebP"),
            Triple("image/gif", "gif", "GIF"),
            Triple("image/svg+xml", "svg", "SVG"),
            Triple("image/tiff", "bin", "TIFF"),
        )) {
            assertEquals(extension, imageExtensionForMime(mime))
            assertEquals(label, imageFormatLabel(mime))
        }
    }
}
