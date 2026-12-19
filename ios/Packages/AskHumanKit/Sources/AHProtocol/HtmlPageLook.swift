/// How the reader draws a page of HTML (docs/specs/html-annotations.md H13, H14).
public enum HtmlPageLook: Equatable, Sendable {
    /// The page as it was written, like a browser tab: no forced scheme or colours, so what the page leaves
    /// unset is the browser's, whatever the app's theme. An attached `.html` file and a page opened by hand.
    case paper
    /// The expanded view of an automatic preview: the page takes the app's type and colours, as it does in the message.
    /// `tokens` are the `--name: value;` declarations the message published to the page and `dark` the scheme they were
    /// read in, so the page stays as it was drawn if the system changes theme while it is open.
    case themed(tokens: String, dark: Bool)

    /// The look an expand message of the message view asks for. A message that is not a plain set of declarations
    /// leaves the page as written: the text ends up in a `<style>` of the page.
    public static func asked(by fields: [String: Any]) -> HtmlPageLook {
        guard fields["preview"] as? String == "auto",
              let tokens = fields["tokens"] as? String,
              let dark = fields["dark"] as? Bool,
              isPlainDeclarations(tokens) else { return .paper }
        return .themed(tokens: tokens, dark: dark)
    }

    /// Custom properties and their values only: nothing that could close the `<style>` or open another rule.
    public static func isPlainDeclarations(_ text: String) -> Bool {
        !text.isEmpty && text.utf8.count <= 16_384
            && !text.contains(where: { "<>{}\\".contains($0) }) && !text.contains("/*")
    }

    /// The scheme a themed page keeps; a page on paper follows the app's.
    public var fixedDark: Bool? {
        if case .themed(_, let dark) = self { return dark }
        return nil
    }

    /// Part of what tells one loaded document from another.
    public var cacheKey: String {
        switch self {
        case .paper: return "p"
        case .themed(let tokens, let dark): return "t\(dark ? "d" : "l")\(tokens.hashValue)"
        }
    }

    /// The `<meta>` the head carries for the scheme: a themed page sits in the app's scheme, a page on paper declares none.
    public var schemeMeta: String {
        switch self {
        case .paper: return ""
        case .themed(_, let dark): return "<meta name=\"color-scheme\" content=\"\(dark ? "dark" : "light")\">\n"
        }
    }

    public static func legacyVars(dark: Bool) -> String {
        dark
            ? "--ah-bg:#1e1e20;--ah-surface:#28282c;--ah-text:rgba(255,255,255,0.92);--ah-muted:rgba(255,255,255,0.58);--ah-border:rgba(255,255,255,0.12);--ah-accent:#0a84ff;"
            : "--ah-bg:#ffffff;--ah-surface:#f5f5f7;--ah-text:rgba(29,29,31,0.92);--ah-muted:rgba(29,29,31,0.58);--ah-border:rgba(0,0,0,0.10);--ah-accent:#007aff;"
    }

    /// The WebMarkdown defaults for pages that have no message to read colours from.
    /// iosHtmlPreview.test.ts checks the palette and the declaration order against render.js.
    public static func tokenDeclarations(dark: Bool, fontSize: Double? = nil) -> String {
        let surface = dark ? "#1c1c1e" : "#ffffff"
        let text = dark ? "#dedee2" : "#303033"
        let textSecondary = dark ? "rgba(235, 235, 245, 0.6)" : "rgba(60, 60, 67, 0.6)"
        let link = dark ? "#75b2ff" : "#1857c8"
        let border = dark ? "rgba(255, 255, 255, 0.09)" : "rgba(0, 0, 0, 0.08)"
        let controlBorder = dark ? "rgba(84, 84, 88, 0.65)" : "rgba(60, 60, 67, 0.29)"
        let cardBg = dark ? "rgba(255, 255, 255, 0.085)" : "rgba(0, 0, 0, 0.05)"
        let bgElevated = dark ? "rgba(255, 255, 255, 0.08)" : "rgba(0, 0, 0, 0.045)"
        let accent = dark ? "#0a84ff" : "#007aff"
        let orange = dark ? "#ff9f0a" : "#ff9500"
        let green = dark ? "#30d158" : "#34c759"
        let greenInk = dark ? "#30d158" : "#1c9b41"
        let purple = dark ? "#bf5af2" : "#af52de"
        let teal = dark ? "#4cc3d9" : "#2fa8bf"
        let redInk = dark ? "#ff453a" : "#e02e2a"
        let orangeInk = dark ? "#ff9f0a" : "#e25507"
        let yellow = dark ? "#ffd60a" : "#ffcc00"
        let pink = dark ? "#ff375f" : "#ff2d55"
        var size = "17px"
        if let fontSize, fontSize.isFinite, fontSize > 0 {
            let value = String(fontSize)
            size = (value.hasSuffix(".0") ? String(value.dropLast(2)) : value) + "px"
        }
        return [
            "--background: \(surface)",
            "--foreground: \(text)",
            "--card: \(cardBg)",
            "--card-foreground: \(text)",
            "--popover: \(surface)",
            "--popover-foreground: \(text)",
            "--primary: \(accent)",
            "--primary-foreground: #ffffff",
            "--secondary: \(bgElevated)",
            "--secondary-foreground: \(text)",
            "--muted: \(bgElevated)",
            "--muted-foreground: \(textSecondary)",
            "--accent: color-mix(in srgb, \(accent) 14%, transparent)",
            "--accent-foreground: \(text)",
            "--destructive: \(redInk)",
            "--border: \(border)",
            "--input: \(controlBorder)",
            "--ring: color-mix(in srgb, \(accent) 45%, transparent)",
            "--blue: \(accent)",
            "--orange: \(orangeInk)",
            "--green: \(greenInk)",
            "--red: \(redInk)",
            "--purple: \(purple)",
            "--yellow: \(yellow)",
            "--viz-series-1: \(accent)",
            "--viz-series-2: \(orange)",
            "--viz-series-3: \(green)",
            "--viz-series-4: \(purple)",
            "--viz-series-5: \(pink)",
            "--viz-series-6: \(teal)",
            "--link: \(link)",
            "--font-sans: -apple-system, \"SF Pro Text\", system-ui, \"Segoe UI\", \"Helvetica Neue\", Arial, \"PingFang SC\", \"Microsoft YaHei\", sans-serif",
            "--font-mono: ui-monospace, \"SF Mono\", SFMono-Regular, Menlo, Consolas, \"Liberation Mono\", monospace",
            "--font-size-base: \(size)",
            "--radius: 8px",
            "--radius-sm: 6px",
            "--radius-lg: 10px",
        ].joined(separator: "; ") + ";"
    }

    public func css(dark: Bool, padding: String, fontSize: Double? = nil) -> String {
        switch self {
        case .paper:
            // Pages opt in to the variables. The browser supplies all unspecified colours and the canvas.
            return ":where(:root){\(Self.legacyVars(dark: dark)) \(Self.tokenDeclarations(dark: dark, fontSize: fontSize))}" +
                ":where(html,body){font-family:-apple-system,BlinkMacSystemFont,\"SF Pro Text\",\"PingFang SC\",sans-serif;line-height:1.5;}" +
                ":where(body){margin:0;padding:\(padding);}"
        case .themed(let tokens, let themedDark):
            // The message is no longer behind the page. Paint its surface beneath the author's body.
            return ":root{color-scheme:\(themedDark ? "dark" : "light");\(Self.legacyVars(dark: themedDark)) \(tokens)}" +
                ":where(html){background:var(--background);}" +
                ":where(html,body){color:var(--foreground);font-family:var(--font-sans);font-size:var(--font-size-base);line-height:1.5;}" +
                ":where(body){margin:0;padding:\(padding);}" +
                ":where(a){color:var(--link);}"
        }
    }

    public static func wrapDocument(
        _ source: String, dark: Bool, look: HtmlPageLook = .paper, padding: String,
        fontSize: Double? = nil, csp: String, extraHead: String = ""
    ) -> String {
        let effectiveDark = look.fixedDark ?? dark
        let theme = effectiveDark ? "dark" : "light"
        let css = look.css(dark: effectiveDark, padding: padding, fontSize: fontSize)
        let inject = """
        <meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="\(csp)">
        <meta name="referrer" content="no-referrer">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        \(look.schemeMeta)<style data-ah-sandbox-theme>\(css)</style>
        <script data-ah-sandbox-theme>if(document.documentElement)document.documentElement.setAttribute("data-theme","\(theme)");</script>\(extraHead)
        """
        if let end = HtmlOpenTag.end(of: "head", in: source) {
            return String(source[..<end]) + "\n" + inject + "\n" + String(source[end...])
        }
        if let end = HtmlOpenTag.end(of: "html", in: source) {
            return String(source[..<end]) + "\n<head>\n" + inject + "\n</head>\n" + String(source[end...])
        }
        return "<!doctype html>\n<html data-theme=\"\(theme)\">\n<head>\n\(inject)\n</head>\n<body>\n\(source)\n</body>\n</html>"
    }
}
