import Security
import UIKit

private func rioKeychainItem(_ account: UnsafePointer<UInt8>) -> [String: Any] {
    [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "com.kiki.desktop.protected-rio",
        kSecAttrAccount as String: String(decoding: UnsafeBufferPointer(start: account, count: 22), as: UTF8.self),
        kSecAttrSynchronizable as String: false,
    ]
}

@_cdecl("kiki_rio_keychain_read")
func rioKeychainRead(_ account: UnsafePointer<UInt8>, _ output: UnsafeMutablePointer<UInt8>, _ capacity: Int) -> Int {
    var query = rioKeychainItem(account)
    query[kSecReturnData as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var value: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &value)
    if status == errSecItemNotFound { return 0 }
    guard status == errSecSuccess, let data = value as? Data,
          !data.isEmpty, data.count <= capacity else { return -1 }
    data.copyBytes(to: output, count: data.count)
    return data.count
}

@_cdecl("kiki_rio_keychain_write")
func rioKeychainWrite(_ account: UnsafePointer<UInt8>, _ bytes: UnsafePointer<UInt8>, _ length: Int, _ replace: Bool) -> Bool {
    let item = rioKeychainItem(account)
    var fields: [String: Any] = [kSecValueData as String: Data(bytes: bytes, count: length)]
    if replace {
        return SecItemUpdate(item as CFDictionary, fields as CFDictionary) == errSecSuccess
    }
    fields[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
    return SecItemAdd(item.merging(fields) { _, updated in updated } as CFDictionary, nil) == errSecSuccess
}

@_cdecl("kiki_rio_observe_activity")
func rioObserveActivity(_ notify: @escaping @convention(c) (Bool) -> Void) {
    let inactive: [Notification.Name] = [
        UIApplication.willResignActiveNotification, UIApplication.didEnterBackgroundNotification,
        UIScene.willDeactivateNotification, UIScene.didEnterBackgroundNotification,
    ]
    for name in inactive {
        NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { _ in notify(false) }
    }
    for name in [UIApplication.didBecomeActiveNotification, UIScene.didActivateNotification] {
        NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { _ in notify(true) }
    }
    notify(UIApplication.shared.applicationState == .active)
}

@_cdecl("kiki_rio_exclude_marker_from_backup")
func rioExcludeMarkerFromBackup(_ path: UnsafePointer<CChar>) -> Bool {
    var url = URL(fileURLWithPath: String(cString: path))
    var resources = URLResourceValues()
    resources.isExcludedFromBackup = true
    do {
        try url.setResourceValues(resources)
        return true
    } catch {
        return false
    }
}
