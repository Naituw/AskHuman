import XCTest

import AHProtocol

final class HtmlPageLookTests: XCTestCase {
    private let tokens = """
    --background: color(display-p3 0.1 0.2 0.3); --foreground: rgb(10, 20, 30);
    --font-sans: "SF Pro Text", sans-serif; --font-size-base: 19px; --link: blue;
    """

    func testOnlyAnAutomaticPreviewWithItsSchemeAndDeclarationsKeepsTheMessageLook() {
        for dark in [false, true] {
            let fields: [String: Any] = ["preview": "auto", "tokens": tokens, "dark": NSNumber(value: dark)]
            XCTAssertEqual(HtmlPageLook.asked(by: fields), .themed(tokens: tokens, dark: dark))
        }
        let invalid: [[String: Any]] = [
            ["preview": "manual", "tokens": tokens, "dark": false],
            ["tokens": tokens, "dark": false],
            ["preview": "auto", "dark": false],
            ["preview": "auto", "tokens": 42, "dark": false],
            ["preview": "auto", "tokens": tokens],
            ["preview": "auto", "tokens": tokens, "dark": "true"],
        ]
        for fields in invalid {
            XCTAssertEqual(HtmlPageLook.asked(by: fields), .paper)
        }
    }

    func testDeclarationsAreBoundedInUTF8AndCannotEscapeTheStyle() {
        let limit = String(repeating: "é", count: 8192)
        XCTAssertTrue(HtmlPageLook.isPlainDeclarations(limit))
        let unsafe = ["<", ">", "{", "}", "\\", "/*"].map { tokens + $0 }
        for value in ["", limit + "x"] + unsafe {
            XCTAssertFalse(HtmlPageLook.isPlainDeclarations(value))
            XCTAssertEqual(HtmlPageLook.asked(by: ["preview": "auto", "tokens": value, "dark": true]), .paper)
        }
    }

    func testPaperPublishesBothPalettesAndLeavesTheCanvasAndColoursToTheBrowser() {
        let look = HtmlPageLook.paper
        XCTAssertNil(look.fixedDark)
        XCTAssertEqual(look.schemeMeta, "")
        let names = """
        background foreground card card-foreground popover popover-foreground primary primary-foreground
        secondary secondary-foreground muted muted-foreground accent accent-foreground destructive border input ring
        blue orange green red purple yellow viz-series-1 viz-series-2 viz-series-3 viz-series-4 viz-series-5 viz-series-6
        link font-sans font-mono font-size-base radius radius-sm radius-lg
        """.split(whereSeparator: \.isWhitespace).map { "--" + $0 }
        let legacy = ["--ah-bg", "--ah-surface", "--ah-text", "--ah-muted", "--ah-border", "--ah-accent"]
        for dark in [false, true] {
            let css = look.css(dark: dark, padding: "16px", fontSize: 19.5)
            let root = css.dropFirst(":where(:root){".count).prefix { $0 != "}" }
            let properties = root.split(separator: ";").map { $0.trimmingCharacters(in: .whitespaces).prefix { $0 != ":" } }
            XCTAssertEqual(properties.map(String.init), legacy + names)
            XCTAssertTrue(css.hasPrefix(":where(:root){\(HtmlPageLook.legacyVars(dark: dark)) \(HtmlPageLook.tokenDeclarations(dark: dark, fontSize: 19.5))}"))
            XCTAssertTrue(css.contains("--primary: \(dark ? "#0a84ff" : "#007aff");"))
            XCTAssertTrue(css.contains("--font-size-base: 19.5px;"))
            let doc = HtmlPageLook.wrapDocument("<p>Plain</p>", dark: dark, padding: "16px", fontSize: 19.5, csp: "default-src 'none'")
            XCTAssertTrue(doc.contains("<style data-ah-sandbox-theme>\(css)</style>"))
            XCTAssertTrue(doc.contains(":where(body){margin:0;padding:16px;}"))
            for forced in ["color-scheme", ":where(html){", "background:var(", "color:", ":where(a)"] {
                XCTAssertFalse(doc.contains(forced), forced)
            }
        }
    }

    func testFontSizeUsesCSSPixelsAndFallsBackForInvalidSizes() {
        for size in [nil, 0, -1, Double.nan, Double.infinity, -Double.infinity, 17.0] {
            XCTAssertTrue(HtmlPageLook.tokenDeclarations(dark: false, fontSize: size).contains("--font-size-base: 17px;"))
        }
        XCTAssertTrue(HtmlPageLook.tokenDeclarations(dark: true, fontSize: 23).contains("--font-size-base: 23px;"))
    }

    func testThemedDocumentsKeepThePublishedSchemeAndTypeAcrossAppearanceChanges() {
        for dark in [false, true] {
            let theme = dark ? "dark" : "light"
            let look = HtmlPageLook.themed(tokens: tokens, dark: dark)
            XCTAssertEqual(look.fixedDark, dark)
            XCTAssertNotEqual(look.cacheKey, HtmlPageLook.paper.cacheKey)
            XCTAssertNotEqual(look.cacheKey, HtmlPageLook.themed(tokens: tokens, dark: !dark).cacheKey)
            let css = look.css(dark: !dark, padding: "16px 16px 88px", fontSize: 21)
            XCTAssertTrue(css.hasPrefix(":root{color-scheme:\(theme);\(HtmlPageLook.legacyVars(dark: dark)) \(tokens)}"))
            XCTAssertTrue(css.contains(":where(html){background:var(--background);}"))
            XCTAssertTrue(css.contains(":where(html,body){color:var(--foreground);font-family:var(--font-sans);font-size:var(--font-size-base);"))
            XCTAssertTrue(css.contains(":where(body){margin:0;padding:16px 16px 88px;}"))
            XCTAssertTrue(css.contains(":where(a){color:var(--link);}"))
            let doc = HtmlPageLook.wrapDocument("<p>Demo</p>", dark: !dark, look: look, padding: "16px 16px 88px", csp: "")
            XCTAssertTrue(doc.contains("<meta name=\"color-scheme\" content=\"\(theme)\">"))
            XCTAssertTrue(doc.contains("<style data-ah-sandbox-theme>\(css)</style>"))
            XCTAssertTrue(doc.contains("<html data-theme=\"\(theme)\">"))
            XCTAssertTrue(doc.contains("setAttribute(\"data-theme\",\"\(theme)\")"))
        }
    }

    func testWrapperKeepsTheAuthorsStyleAndPutsTheBridgeAfterTheThemeInTheHead() {
        let style = "<style>.card{background:var(--card)}</style>"
        let body = "<div class=\"card\">Demo</div>"
        let extra = "\n<script data-ah-sandbox-annotator>start()</script>"
        let policy = "default-src 'none'; style-src 'unsafe-inline'"
        let head = "<html><HEAD lang=\"en\">"
        let html = "<html lang=\"en\">"
        for (source, prefix, suffix) in [
            (style + body, "<!doctype html>\n<html data-theme=\"light\">\n<head>", "</head>\n<body>\n\(style + body)\n</body>\n</html>"),
            (head + style + "</HEAD>" + body + "</html>", head, style + "</HEAD>" + body + "</html>"),
            (html + style + body + "</html>", html + "\n<head>", "</head>\n" + style + body + "</html>"),
        ] {
            let doc = HtmlPageLook.wrapDocument(source, dark: false, padding: "16px", csp: policy, extraHead: extra)
            XCTAssertTrue(doc.hasPrefix(prefix + "\n<meta charset=\"utf-8\">"))
            XCTAssertTrue(doc.contains("<meta http-equiv=\"Content-Security-Policy\" content=\"\(policy)\">"))
            XCTAssertTrue(doc.hasSuffix("</script>" + extra + "\n" + suffix))
            XCTAssertEqual(doc.components(separatedBy: style).count, 2)
        }
    }
}
