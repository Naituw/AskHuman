import XCTest
@testable import AHProtocol

final class DeviceIconTests: XCTestCase {
    func testCanonicalCasesAndSFSymbols() {
        XCTAssertEqual(DeviceIcon.allCases.count, 12)
        XCTAssertEqual(DeviceIcon.macbook.sfSymbol, "laptopcomputer")
        XCTAssertEqual(DeviceIcon.macMini.sfSymbol, "macmini")
        XCTAssertEqual(DeviceIcon.macStudio.sfSymbol, "macstudio")
        XCTAssertEqual(DeviceIcon.imac.sfSymbol, "desktopcomputer")
        XCTAssertEqual(DeviceIcon.macPro.sfSymbol, "macpro.gen3")
        XCTAssertEqual(DeviceIcon.pc.sfSymbol, "pc")
        XCTAssertEqual(DeviceIcon.server.sfSymbol, "server.rack")
        XCTAssertEqual(DeviceIcon.cloud.sfSymbol, "cloud")
        XCTAssertEqual(DeviceIcon.iphone.sfSymbol, "iphone")
        XCTAssertEqual(DeviceIcon.ipad.sfSymbol, "ipad")
        XCTAssertEqual(DeviceIcon(wireValue: "android-phone"), .androidPhone)
        XCTAssertEqual(DeviceIcon(wireValue: "android-tablet"), .androidTablet)
    }

    func testWireValueNormalizationAndFallback() {
        XCTAssertEqual(DeviceIcon(wireValue: "  Mac-Studio\n"), .macStudio)
        XCTAssertEqual(DeviceIcon(wireValue: "ipad"), .ipad)
        XCTAssertNil(DeviceIcon(wireValue: ""))
        XCTAssertNil(DeviceIcon(wireValue: "future-device"))
        XCTAssertNil(DeviceIcon(wireValue: nil))

        XCTAssertEqual(DeviceIcon.effective(override: "server", reported: "mac-mini"), .server)
        XCTAssertEqual(DeviceIcon.effective(override: nil, reported: "mac-mini"), .macMini)
        XCTAssertEqual(DeviceIcon.effective(override: "unknown", reported: "imac"), .imac)
        XCTAssertEqual(DeviceIcon.effective(override: nil, reported: nil), .pc)
        XCTAssertEqual(DeviceIcon.effective(override: nil, reported: "future-device"), .pc)
        XCTAssertEqual(DeviceIcon.effective(override: "unknown", reported: "unknown", fallback: .iphone), .iphone)
    }

    func testWireMessagesCarryOptionalIconFields() throws {
        let hello = Hello(nonce: "n1", appVer: "1.0", deviceName: "My iPad", deviceIcon: "ipad")
        let encoded = try JSONEncoder().encode(hello)
        let decoded = try JSONDecoder().decode(Hello.self, from: encoded)
        XCTAssertEqual(decoded.deviceIcon, "ipad")

        let legacyHello = try JSONDecoder().decode(
            Hello.self,
            from: Data(#"{"nonce":"n1","proto":1,"appVer":"1.0","deviceName":"Phone"}"#.utf8)
        )
        XCTAssertNil(legacyHello.deviceIcon)

        let info = try JSONDecoder().decode(
            MacInfo.self,
            from: Data(#"{"macName":"Studio","macIcon":"mac-studio"}"#.utf8)
        )
        XCTAssertEqual(info.macName, "Studio")
        XCTAssertEqual(info.macIcon, "mac-studio")
    }
}
