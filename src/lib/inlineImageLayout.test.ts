import { describe, expect, it } from "vitest";
import { fitDisplayBox, parseJpegDimensionsFromThumb, remoteThumbDataUrl } from "./inlineImageLayout";

describe("inline image layout", () => {
  it.each([240, 160, 120])("aligns a %ipx landscape thumbnail", width => {
    expect(fitDisplayBox(width, width / 2)).toEqual({ w: 240, h: 120 });
  });

  it("bounds portraits and squares and preserves tiny icons", () => {
    expect(fitDisplayBox(80, 160)).toEqual({ w: 100, h: 200 });
    expect(fitDisplayBox(100, 100)).toEqual({ w: 200, h: 200 });
    expect(fitDisplayBox(63, 32)).toEqual({ w: 63, h: 32 });
  });

  it.each([0xc0, 0xc2])("reads JPEG frame marker %i through an APP segment", marker => {
    const data = btoa(String.fromCharCode(0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2,
      0xff, marker, 0, 11, 8, 0, 80, 0, 160, 1, 1, 0x11, 0, 0xff, 0xd9));
    const wire = data.replaceAll("/", "_").replaceAll("+", "-").replace(/=+$/, "");
    for (const value of [data, wire, remoteThumbDataUrl(wire)]) {
      expect(parseJpegDimensionsFromThumb(value)).toEqual({ w: 160, h: 80 });
    }
  });

  it.each([null, "", "not base64!", "AAAA", "_9j_wAAL", "data:broken"])("rejects invalid input %s", input => {
    expect(parseJpegDimensionsFromThumb(input)).toBeNull();
  });

  it("normalizes the wire alphabet and padding exactly once", () => {
    const url = "data:image/jpeg;base64,/+8=";
    expect(remoteThumbDataUrl("_-8")).toBe(url);
    expect(remoteThumbDataUrl(url)).toBe(url);
    expect(remoteThumbDataUrl(null)).toBe("");
  });
});
