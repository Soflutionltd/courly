import Foundation
import Security
import UserNotifications

private final class NoRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

final class NotificationService: UNNotificationServiceExtension {
    private let lock = NSLock()
    private var completion: ((UNNotificationContent) -> Void)?
    private var original: UNNotificationContent?
    private var work: Task<Void, Never>?

    private func account(_ key: String) -> [String: String]? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrAccessGroup as String: "TB8CC687M3.com.soflution.courly.preview",
            kSecAttrService as String: "courly.lock.preview",
            kSecAttrAccount as String: "graph",
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne
        ]
        var stored: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &stored) == errSecSuccess,
              let bytes = stored as? Data,
              let accounts = try? JSONDecoder().decode([String:[String:String]].self, from: bytes)
        else { return nil }
        return accounts[key]
    }

    override func didReceive(_ request: UNNotificationRequest,
                             withContentHandler handler: @escaping (UNNotificationContent) -> Void) {
        let content = request.content
        lock.lock()
        original = content
        completion = handler
        work = Task {
            guard let mailbox = content.userInfo["mailbox"] as? String,
                  let item = content.userInfo["item"] as? String,
                  item.range(of: "^[A-Za-z0-9_+=-]{1,1024}$", options: .regularExpression) != nil,
                  let credentials = account(mailbox),
                  let excerpt = try? await preview(item, credentials),
                  !excerpt.isEmpty, !Task.isCancelled,
                  account(mailbox) != nil,
                  let alert = content.mutableCopy() as? UNMutableNotificationContent
            else { finish(nil); return }
            alert.body = excerpt
            finish(alert)
        }
        lock.unlock()
    }

    private func preview(_ item: String, _ credentials: [String:String]) async throws -> String {
        guard let refresh = credentials["refresh"], let client = credentials["client"] else { return "" }
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 6
        config.timeoutIntervalForResource = 9
        config.urlCache = nil
        config.httpShouldSetCookies = false
        let session = URLSession(configuration: config, delegate: NoRedirect(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        var auth = URLRequest(url: URL(string: "https://login.microsoftonline.com/common/oauth2/v2.0/token")!)
        auth.httpMethod = "POST"
        auth.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        let fields = ["grant_type":"refresh_token", "client_id":client, "refresh_token":refresh,
                      "scope":"https://graph.microsoft.com/Mail.ReadWrite offline_access"]
        auth.httpBody = Data(fields.map { key, value in
            key + "=" + (value.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "")
        }.joined(separator: "&").utf8)
        let (bytes, response) = try await session.data(for: auth)
        guard (response as? HTTPURLResponse)?.statusCode == 200,
              let grant = try JSONSerialization.jsonObject(with: bytes) as? [String:Any],
              let access = grant["access_token"] as? String else { return "" }
        var message = URLRequest(url: URL(string: "https://graph.microsoft.com/v1.0/me/messages/\(item)?$select=bodyPreview")!)
        message.setValue("Bearer " + access, forHTTPHeaderField: "Authorization")
        let (body, status) = try await session.data(for: message)
        guard (status as? HTTPURLResponse)?.statusCode == 200,
              let row = try JSONSerialization.jsonObject(with: body) as? [String:Any],
              let text = row["bodyPreview"] as? String else { return "" }
        let clean = text.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
        return clean.count > 180 ? String(clean.prefix(179)) + "…" : clean
    }

    private func finish(_ content: UNNotificationContent?) {
        lock.lock()
        let callback = completion
        let alert = content ?? original
        completion = nil
        work?.cancel()
        work = nil
        lock.unlock()
        if let alert { callback?(alert) }
    }

    override func serviceExtensionTimeWillExpire() { finish(nil) }
}
