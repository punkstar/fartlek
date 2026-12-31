import Foundation
import Security
let a = CommandLine.arguments
if ProcessInfo.processInfo.environment["QUIET"] != nil { SecKeychainSetUserInteractionAllowed(false) }
func base() -> [String: Any] { [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "fartlek-probe", kSecAttrAccount as String: "github.com"] }
func say(_ s: OSStatus) -> String { "\(s) \(SecCopyErrorMessageString(s, nil) as String? ?? "")" }
switch a[1] {
case "set":
  var q = base(); q[kSecValueData as String] = a[2].data(using: .utf8)!
  var s = SecItemAdd(q as CFDictionary, nil); print("add", say(s))
  if s == errSecDuplicateItem { s = SecItemUpdate(base() as CFDictionary, [kSecValueData as String: a[2].data(using: .utf8)!] as CFDictionary); print("update", say(s)) }
case "get":
  var q = base(); q[kSecReturnData as String] = true; var r: CFTypeRef?
  let s = SecItemCopyMatching(q as CFDictionary, &r); print("got", say(s), (r as? Data).map { String(data: $0, encoding: .utf8)! } ?? "-")
default: print("delete", say(SecItemDelete(base() as CFDictionary)))
}
