import Foundation

// WebKit's macOS text checker reads this preference once, before the first edit.
// Override it only in the popup process. Keep spellcheck and intentional curly quotes intact.
@_cdecl("ah_preserve_popup_quotes")
func preservePopupQuotes() {
    let defaults = UserDefaults.standard
    var arguments = defaults.volatileDomain(forName: UserDefaults.argumentDomain)
    arguments["WebAutomaticQuoteSubstitutionEnabled"] = false
    defaults.setVolatileDomain(arguments, forName: UserDefaults.argumentDomain)
}
