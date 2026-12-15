import { describe, expect, it } from "vitest";
import { markBlockOf } from "./sessionMarkHosts";

describe("markBlockOf", () => {
  it("lets a paired, online Mac that takes the message be asked", () => {
    expect(markBlockOf({ online: true, caps: { sessionMarks: true } })).toBeNull();
  });

  it("names why a Mac cannot be asked, in the order the person can act on", () => {
    expect(markBlockOf(null)).toBe("notPaired");
    expect(markBlockOf(undefined)).toBe("notPaired");
    // Offline comes before too old: the Mac's version is only known once it is online.
    expect(markBlockOf({ online: false, caps: {} })).toBe("offline");
    expect(markBlockOf({ online: true, caps: {} })).toBe("tooOld");
    expect(markBlockOf({ online: true, caps: null })).toBe("tooOld");
    expect(markBlockOf({ online: true })).toBe("tooOld");
    expect(markBlockOf({ online: true, caps: { sessionMarks: false } })).toBe("tooOld");
  });
});
