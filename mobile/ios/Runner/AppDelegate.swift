import AudioToolbox
import Contacts
import ContactsUI
import CryptoKit
import Flutter
import NaturalLanguage
import Security
import Translation
import UIKit
import PhotosUI
import QuickLook
import VisionKit
import UniformTypeIdentifiers
import UserNotifications

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  private let push = PushRegistration()

  override func application(
    _ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data
  ) {
    push.registered(deviceToken)
    super.application(application, didRegisterForRemoteNotificationsWithDeviceToken: deviceToken)
  }

  override func application(
    _ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error
  ) {
    push.failed()
    super.application(application, didFailToRegisterForRemoteNotificationsWithError: error)
  }

  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    AttachmentViewer.register(with: engineBridge.applicationRegistrar.messenger())
    AttachmentPicker.register(with: engineBridge.applicationRegistrar.messenger())
    EmailPicker.register(with: engineBridge.applicationRegistrar.messenger())
    MailChime.register(with: engineBridge.applicationRegistrar.messenger(), push: push)
    MailTranslator.register(with: engineBridge.applicationRegistrar.messenger())
  }
}

private final class EmailPicker: NSObject, CNContactPickerDelegate, UIAdaptivePresentationControllerDelegate {
  private var pending: FlutterResult?

  static func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "courly/contacts", binaryMessenger: messenger)
    let handler = EmailPicker()
    channel.setMethodCallHandler { call, result in
      switch call.method {
      case "pickEmail":
        handler.present(result)
      case "requestContactAccess":
        guard CNContactStore.authorizationStatus(for: .contacts) == .notDetermined else {
          result(handler.authorized)
          return
        }
        CNContactStore().requestAccess(for: .contacts) { granted, error in
          DispatchQueue.main.async {
            if error != nil && CNContactStore.authorizationStatus(for: .contacts) == .notDetermined {
              result(FlutterError(code: "unavailable", message: nil, details: nil))
            } else {
              result(granted || handler.authorized)
            }
          }
        }
      case "thumbnail":
        guard let email = call.arguments as? String, handler.authorized else { result(nil); return }
        handler.queue.async {
          let matches = try? CNContactStore().unifiedContacts(
            matching: CNContact.predicateForContacts(matchingEmailAddress: email),
            keysToFetch: [CNContactThumbnailImageDataKey as CNKeyDescriptor])
          let photo = matches?.first?.thumbnailImageData
          DispatchQueue.main.async { result(photo.map { FlutterStandardTypedData(bytes: $0) }) }
        }
      case "suggestEmails":
        guard let query = call.arguments as? String, !query.isEmpty else {
          result([])
          return
        }
        handler.suggest(query, result)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
    for event in [Notification.Name.CNContactStoreDidChange, UIApplication.didEnterBackgroundNotification] {
      NotificationCenter.default.addObserver(handler, selector: #selector(clearIndex), name: event, object: nil)
    }
  }

  private let queue = DispatchQueue(label: "courly.contactSearch", qos: .userInitiated)
  private var index: [(name: String, email: String)]?

  private var authorized: Bool {
    let status = CNContactStore.authorizationStatus(for: .contacts)
    if #available(iOS 18.0, *), status == .limited { return true }
    return status == .authorized
  }

  @objc private func clearIndex() {
    queue.async { self.index = nil }
  }

  private func suggest(_ query: String, _ result: @escaping FlutterResult) {
    guard authorized else {
      clearIndex()
      if CNContactStore.authorizationStatus(for: .contacts) == .notDetermined {
        result(FlutterError(code: "needs_access", message: nil, details: nil))
      } else {
        result([])
      }
      return
    }
    queue.async {
      do {
        if self.index == nil {
          let request = CNContactFetchRequest(keysToFetch: [
            CNContactGivenNameKey as CNKeyDescriptor,
            CNContactFamilyNameKey as CNKeyDescriptor,
            CNContactOrganizationNameKey as CNKeyDescriptor,
            CNContactEmailAddressesKey as CNKeyDescriptor,
          ])
          var entries: [(String, String)] = []
          try CNContactStore().enumerateContacts(with: request) { contact, _ in
            let name = [contact.givenName, contact.familyName].filter { !$0.isEmpty }.joined(separator: " ")
            for address in contact.emailAddresses {
              let email = (address.value as String).trimmingCharacters(in: .whitespacesAndNewlines)
              entries.append((name.isEmpty ? contact.organizationName : name, email))
            }
          }
          self.index = entries
        }
        let matches = (self.index ?? []).lazy.filter {
          let options: String.CompareOptions = [.anchored, .caseInsensitive, .diacriticInsensitive]
          return $0.email.range(of: query, options: options) != nil ||
            $0.name.components(separatedBy: CharacterSet.alphanumerics.inverted).contains {
              $0.range(of: query, options: options) != nil
            }
        }.prefix(50).map { ["name": $0.name, "email": $0.email] }
        let rows = Array(matches)
        DispatchQueue.main.async {
          if self.authorized { result(rows) } else { result([]) }
        }
      } catch {
        DispatchQueue.main.async { result(FlutterError(code: "unavailable", message: nil, details: nil)) }
      }
    }
  }

  private func present(_ result: @escaping FlutterResult) {
    guard pending == nil else {
      result(FlutterError(code: "busy", message: nil, details: nil))
      return
    }
    guard let presenter = UIApplication.shared.connectedScenes
      .compactMap({ $0 as? UIWindowScene })
      .first(where: { $0.activationState == .foregroundActive })?
      .windows.first(where: { $0.isKeyWindow })?.rootViewController,
      presenter.presentedViewController == nil
    else {
      result(FlutterError(code: "unavailable", message: nil, details: nil))
      return
    }

    let picker = CNContactPickerViewController()
    picker.delegate = self
    picker.displayedPropertyKeys = [CNContactEmailAddressesKey]
    picker.predicateForEnablingContact = NSPredicate(format: "emailAddresses.@count > 0")
    picker.predicateForSelectionOfContact = NSPredicate(value: false)
    picker.predicateForSelectionOfProperty = NSPredicate(format: "key == %@", CNContactEmailAddressesKey)
    pending = result
    picker.presentationController?.delegate = self
    presenter.present(picker, animated: true)
  }

  func contactPicker(_ picker: CNContactPickerViewController, didSelect property: CNContactProperty) {
    guard property.key == CNContactEmailAddressesKey,
      let email = (property.value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
      !email.isEmpty
    else {
      finish(FlutterError(code: "invalid_email", message: nil, details: nil))
      return
    }
    finish(email)
  }

  func contactPickerDidCancel(_ picker: CNContactPickerViewController) {
    finish(nil)
  }

  func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
    finish(nil)
  }

  private func finish(_ value: Any?) {
    let result = pending
    pending = nil
    result?(value)
  }
}

// Flutter and UIApplication deliver callbacks on the main queue.
private final class PushRegistration {
  private var pending: [FlutterResult] = []
  private var attempt: UUID?
  private var awaitingToken = false
  private let keychain = DispatchQueue(label: "courly.push.keychain")

  func register(_ reply: @escaping FlutterResult) {
    pending.append(reply)
    guard attempt == nil else { return }
    let id = UUID()
    attempt = id
    DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
      guard let self, self.attempt == id else { return }
      self.fail()
    }
    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) {
      granted, error in
      DispatchQueue.main.async {
        guard self.attempt == id else { return }
        guard error == nil, granted else {
          self.fail(error == nil ? "denied" : "unavailable")
          return
        }
        self.awaitingToken = true
        UIApplication.shared.registerForRemoteNotifications()
      }
    }
  }

  func registered(_ token: Data) {
    guard awaitingToken, let id = attempt else { return }
    awaitingToken = false
    guard !token.isEmpty else {
      fail()
      return
    }
    keychain.async {
      let secret = Self.loadSecret()
      let profile = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision")
        .flatMap { try? Data(contentsOf: $0) }
      let build = profile.map { Self.hex(Data(SHA256.hash(data: $0))) }
      DispatchQueue.main.async {
        guard self.attempt == id else { return }
        guard let secret, let build else {
          self.fail()
          return
        }
        self.finish(["token": Self.hex(token), "secret": Self.hex(secret), "build": build])
      }
    }
  }

  func stop(_ reply: @escaping FlutterResult) {
    keychain.async {
      guard let secret = Self.loadSecret(create: false) else {
        DispatchQueue.main.async { reply(nil) }
        return
      }
      guard let profile = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision")
        .flatMap({ try? Data(contentsOf: $0) }),
        let url = URL(string: "https://relay.soflution.com/courly-notify/devices") else {
        DispatchQueue.main.async { reply(FlutterError(code: "profile", message: nil, details: nil)) }
        return
      }
      var request = URLRequest(url: url, timeoutInterval: 12)
      request.httpMethod = "POST"
      request.setValue("application/json", forHTTPHeaderField: "Content-Type")
      request.setValue(Self.hex(Data(SHA256.hash(data: profile))), forHTTPHeaderField: "X-Courly-Build")
      request.httpBody = try? JSONSerialization.data(withJSONObject: ["unsubscribe": Self.hex(secret)])
      let session = URLSession(configuration: .ephemeral, delegate: NoPushRedirect(), delegateQueue: nil)
      session.dataTask(with: request) { _, response, _ in
        session.finishTasksAndInvalidate()
        let ok = (response as? HTTPURLResponse)?.statusCode == 204
        DispatchQueue.main.async {
          reply(ok ? nil : FlutterError(code: "unregister", message: nil, details: nil))
        }
      }.resume()
    }
  }

  func failed() {
    guard awaitingToken else { return }
    fail()
  }

  private func fail(_ code: String = "unavailable") {
    finish(FlutterError(code: code, message: nil, details: nil))
  }

  private func finish(_ value: Any) {
    let replies = pending
    pending.removeAll()
    attempt = nil
    awaitingToken = false
    for reply in replies { reply(value) }
  }

  private static func hex(_ bytes: Data) -> String {
    bytes.map { String(format: "%02x", $0) }.joined()
  }

  private static func loadSecret(create: Bool = true) -> Data? {
    guard let bundle = Bundle.main.bundleIdentifier else { return nil }
    var item: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: bundle + ".push",
      kSecAttrAccount as String: "registration-secret",
      kSecAttrSynchronizable as String: false,
      kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    ]
    var query = item
    query[kSecReturnData as String] = true
    var stored: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &stored)
    if status == errSecSuccess {
      guard let secret = stored as? Data, secret.count == 32 else { return nil }
      return secret
    }
    guard create, status == errSecItemNotFound else { return nil }
    var bytes = [UInt8](repeating: 0, count: 32)
    guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else {
      return nil
    }
    let secret = Data(bytes)
    item[kSecValueData as String] = secret
    guard SecItemAdd(item as CFDictionary, nil) == errSecSuccess else { return nil }
    return secret
  }
}

private enum MailChime {
  static func register(with messenger: FlutterBinaryMessenger, push: PushRegistration) {
    let channel = FlutterMethodChannel(name: "courly/chime", binaryMessenger: messenger)
    let key = "courly.foregroundChime"
    UserDefaults.standard.register(defaults: [key: true])
    channel.setMethodCallHandler { call, result in
      let defaults = UserDefaults.standard
      switch call.method {
      case "enabled":
        result(defaults.bool(forKey: key))
      case "setEnabled":
        guard let enabled = call.arguments as? Bool else {
          result(FlutterError(code: "invalid", message: "Expected a Boolean", details: nil))
          return
        }
        defaults.set(enabled, forKey: key)
        result(nil)
      case "stopPush":
        push.stop(result)
      case "registerPush":
        guard call.arguments == nil else {
          result(FlutterError(code: "unavailable", message: nil, details: nil))
          return
        }
        push.register(result)
      case "testNotification":
        let center = UNUserNotificationCenter.current()
        let french = call.arguments as? Bool == true
        center.requestAuthorization(options: [.alert, .sound]) { granted, error in
          guard error == nil && granted else {
            DispatchQueue.main.async {
              result(FlutterError(code: error == nil ? "denied" : "unavailable",
                                  message: nil, details: nil))
            }
            return
          }
          let content = UNMutableNotificationContent()
          content.title = "Courly"
          content.body = french ? "Notification de test" : "Test notification"
          if defaults.bool(forKey: key) {
            content.sound = UNNotificationSound(named: UNNotificationSoundName("Courly-Plume.wav"))
          }
          let request = UNNotificationRequest(
            identifier: "courly.settings.preview", content: content,
            trigger: UNTimeIntervalNotificationTrigger(timeInterval: 10, repeats: false))
          center.add(request) { failure in
            DispatchQueue.main.async {
              if failure != nil {
                result(FlutterError(code: "unavailable", message: nil, details: nil))
              } else {
                result(nil)
              }
            }
          }
        }
      case "notificationSettings":
        let target: String
        if #available(iOS 16.0, *) {
          target = UIApplication.openNotificationSettingsURLString
        } else {
          target = UIApplication.openSettingsURLString
        }
        guard let url = URL(string: target) else {
          result(FlutterError(code: "unavailable", message: nil, details: nil))
          return
        }
        UIApplication.shared.open(url) { opened in
          if opened { result(nil) }
          else { result(FlutterError(code: "unavailable", message: nil, details: nil)) }
        }
      case "play":
        guard defaults.bool(forKey: key), UIApplication.shared.applicationState == .active else {
          result(nil)
          return
        }
        var sound: SystemSoundID = 0
        guard let url = Bundle.main.url(forResource: "Courly-Plume", withExtension: "wav"),
              AudioServicesCreateSystemSoundID(url as CFURL, &sound) == noErr else {
          result(FlutterError(code: "audio", message: "Unable to load Plume", details: nil))
          return
        }
        let soundID = sound
        AudioServicesPlaySystemSoundWithCompletion(soundID) {
          AudioServicesDisposeSystemSoundID(soundID)
        }
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
  }
}

/// Translation of a mail on the phone, through the system's own engine:
/// nothing is sent anywhere. Dart reaches it on the `courly/translate`
/// channel (`lib/translator.dart`); the desktop app has the same two
/// operations in `crates/app/macos/courly-translate.swift`.
enum MailTranslator {
  /// Below this, the recognizer is guessing: short or mixed text.
  private static let minimumConfidence = 0.6

  static func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "courly/translate", binaryMessenger: messenger)
    channel.setMethodCallHandler { call, result in
      let arguments = call.arguments as? [String: Any] ?? [:]
      switch call.method {
      case "detect":
        detect(arguments, result: result)
      case "translate":
        translate(arguments, result: result)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
  }

  /// Recognize the language of `text` and say whether it can be translated
  /// into `target`. The answer's `status` is "installed", "supported" (the
  /// language is not downloaded), "unsupported", "same", "unknown" or
  /// "unsupported_os".
  private static func detect(_ arguments: [String: Any], result: @escaping FlutterResult) {
    guard let text = arguments["text"] as? String, !text.isEmpty,
      let targetCode = arguments["target"] as? String
    else {
      result(["status": "unknown"])
      return
    }
    let recognizer = NLLanguageRecognizer()
    recognizer.processString(text)
    guard let dominant = recognizer.dominantLanguage,
      let confidence = recognizer.languageHypotheses(withMaximum: 1)[dominant],
      confidence >= minimumConfidence
    else {
      result(["status": "unknown"])
      return
    }
    let code = dominant.rawValue
    let uiLocale = Locale(identifier: arguments["ui"] as? String ?? targetCode)
    var answer: [String: Any] = ["source": code]
    if let name = uiLocale.localizedString(forIdentifier: code) {
      answer["source_name"] = name
    }
    if baseLanguage(code) == baseLanguage(targetCode) {
      answer["status"] = "same"
      result(answer)
      return
    }
    guard #available(iOS 26.0, *) else {
      answer["status"] = "unsupported_os"
      result(answer)
      return
    }
    let source = Locale.Language(identifier: code)
    let target = Locale.Language(identifier: targetCode)
    Task {
      let status: String
      switch await LanguageAvailability().status(from: source, to: target) {
      case .installed: status = "installed"
      case .supported: status = "supported"
      case .unsupported: status = "unsupported"
      @unknown default: status = "unsupported"
      }
      var finished = answer
      finished["status"] = status
      let reply = finished
      await MainActor.run { result(reply) }
    }
  }

  /// The language of a code without its script or region ("zh-Hans" gives
  /// "zh"), to tell a mail already in the reader's language.
  private static func baseLanguage(_ code: String) -> String {
    let base = code.split(whereSeparator: { $0 == "-" || $0 == "_" }).first
    return base.map { $0.lowercased() } ?? code.lowercased()
  }

  /// Translate `segments` from `source` into `target`, in order.
  private static func translate(_ arguments: [String: Any], result: @escaping FlutterResult) {
    guard let segments = arguments["segments"] as? [String],
      let sourceCode = arguments["source"] as? String,
      let targetCode = arguments["target"] as? String
    else {
      result(
        FlutterError(
          code: "bad_request",
          message: "a translation needs its source, its target and its segments",
          details: nil))
      return
    }
    guard #available(iOS 26.0, *) else {
      result(
        FlutterError(
          code: "unsupported_os", message: "translation needs iOS 26 or later", details: nil))
      return
    }
    Task {
      let session = TranslationSession(
        installedSource: Locale.Language(identifier: sourceCode),
        target: Locale.Language(identifier: targetCode))
      let requests = segments.enumerated().map { index, segment in
        TranslationSession.Request(sourceText: segment, clientIdentifier: String(index))
      }
      do {
        let responses = try await session.translations(from: requests)
        var translated = segments
        for response in responses {
          if let identifier = response.clientIdentifier, let index = Int(identifier),
            translated.indices.contains(index)
          {
            translated[index] = response.targetText
          }
        }
        let reply = translated
        await MainActor.run { result(reply) }
      } catch {
        let message = String(describing: error)
        await MainActor.run {
          result(FlutterError(code: "translation_failed", message: message, details: nil))
        }
      }
    }
  }
}

private final class NoPushRedirect: NSObject, URLSessionTaskDelegate {
  func urlSession(_ session: URLSession, task: URLSessionTask,
                  willPerformHTTPRedirection response: HTTPURLResponse,
                  newRequest request: URLRequest,
                  completionHandler: @escaping (URLRequest?) -> Void) {
    completionHandler(nil)
  }
}

private final class AttachmentDocument: NSObject, QLPreviewControllerDataSource {
  let file: URL

  init(_ file: URL) { self.file = file }

  func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }
  func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem {
    file as NSURL
  }
}

private final class AttachmentViewer: NSObject, QLPreviewControllerDelegate,
    UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate {
  private var document: AttachmentDocument?
  private var pending: FlutterResult?

  static func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "courly/attachmentViewer", binaryMessenger: messenger)
    let viewer = AttachmentViewer()
    channel.setMethodCallHandler { call, reply in
      viewer.present(call, reply: reply)
    }
  }

  private func present(_ call: FlutterMethodCall, reply: @escaping FlutterResult) {
    guard let args = call.arguments as? [String: String], let path = args["path"],
          path.range(of: #"^attachment_fetch_tmp/[a-f0-9]{64}-[a-f0-9-]{36}\z"#,
                     options: .regularExpression) != nil,
          let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
      reply(FlutterError(code: "invalid", message: nil, details: nil))
      return
    }
    let source = support.appendingPathComponent(path)
    // The engine creates a unique extraction per request. Consume it even on cancellation.
    defer {
      if FileManager.default.fileExists(atPath: source.path) {
        try? FileManager.default.removeItem(at: source)
      }
    }
    if call.method == "discard" {
      reply(nil)
      return
    }
    guard ["preview", "share", "save"].contains(call.method),
          let name = args["filename"], let mime = args["mime"] else {
      reply(FlutterError(code: "invalid", message: nil, details: nil))
      return
    }
    guard pending == nil, let presenter = UIApplication.shared.connectedScenes
      .compactMap({ $0 as? UIWindowScene }).first(where: { $0.activationState == .foregroundActive })?
      .windows.first(where: { $0.isKeyWindow })?.rootViewController,
      presenter.presentedViewController == nil else {
      reply(FlutterError(code: "busy", message: nil, details: nil))
      return
    }
    let file: URL
    do {
      file = try Self.prepare(source: source, name: name, mime: mime)
    } catch {
      reply(FlutterError(code: "file", message: nil, details: nil))
      return
    }
    pending = reply
    document = AttachmentDocument(file)
    let controller: UIViewController
    if call.method == "preview", QLPreviewController.canPreview(file as NSURL) {
      let preview = QLPreviewController()
      preview.dataSource = document
      preview.delegate = self
      controller = preview
    } else if call.method == "save" {
      let picker = UIDocumentPickerViewController(forExporting: [file], asCopy: true)
      picker.delegate = self
      controller = picker
    } else {
      // Unsupported formats can still be saved or opened in another app.
      let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
      sheet.completionWithItemsHandler = { [weak self] _, _, _, error in
        self?.finish(error: error)
      }
      if let popover = sheet.popoverPresentationController {
        popover.sourceView = presenter.view
        popover.sourceRect = CGRect(x: presenter.view.bounds.midX, y: presenter.view.bounds.midY,
                                    width: 1, height: 1)
        popover.permittedArrowDirections = []
      }
      controller = sheet
    }
    presenter.present(controller, animated: true)
    if !(controller is UIActivityViewController) {
      controller.presentationController?.delegate = self
    }
  }

  private static func prepare(source: URL, name: String, mime: String) throws -> URL {
    let manager = FileManager.default
    let attributes = try source.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
    guard attributes.isRegularFile == true, attributes.isSymbolicLink != true else {
      throw CocoaError(.fileReadInvalidFileName)
    }
    // Never use a sender-supplied path. Keep a distinct directory even for identical names.
    let unsafe = CharacterSet(charactersIn: "/\\:").union(.controlCharacters)
    var filename = name.components(separatedBy: unsafe).joined(separator: "_")
      .trimmingCharacters(in: .whitespacesAndNewlines.union(CharacterSet(charactersIn: ".")))
    let defaultName = Bundle.main.preferredLocalizations.first == "fr" ? "Pièce jointe" : "Attachment"
    if filename.isEmpty { filename = defaultName }
    if (filename as NSString).pathExtension.isEmpty,
       let suffix = UTType(mimeType: mime)?.preferredFilenameExtension {
      filename += "." + suffix
    }
    if filename.utf8.count > 240 {
      let suffix = (filename as NSString).pathExtension
      filename = defaultName + (suffix.isEmpty || suffix.utf8.count > 32 ? "" : "." + suffix)
    }
    let folder = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    try manager.createDirectory(at: folder, withIntermediateDirectories: false)
    let file = folder.appendingPathComponent(filename)
    do {
      try manager.moveItem(at: source, to: file)
      return file
    } catch {
      try? manager.removeItem(at: folder)
      throw error
    }
  }

  private func finish(error: Error? = nil) {
    guard let reply = pending, let file = document?.file else { return }
    pending = nil
    document = nil
    try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
    if error != nil {
      reply(FlutterError(code: "share", message: nil, details: nil))
    } else {
      reply(nil)
    }
  }

  func previewControllerDidDismiss(_ controller: QLPreviewController) { finish() }
  func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) { finish() }
  func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { finish() }
  func presentationControllerDidDismiss(_ presentationController: UIPresentationController) { finish() }
}

private final class AttachmentPicker: NSObject, UIDocumentPickerDelegate, PHPickerViewControllerDelegate,
    UIImagePickerControllerDelegate, UINavigationControllerDelegate, VNDocumentCameraViewControllerDelegate,
    UIAdaptivePresentationControllerDelegate {
  private var pending: FlutterResult?
  private var remaining = 0

  static func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "courly/attachments", binaryMessenger: messenger)
    let handler = AttachmentPicker()
    channel.setMethodCallHandler { call, reply in
      guard let budget = call.arguments as? Int, budget > 0 else {
        reply(FlutterError(code: "size", message: nil, details: nil))
        return
      }
      handler.open(call.method, budget: budget, reply: reply)
    }
  }

  private func open(_ action: String, budget: Int, reply: @escaping FlutterResult) {
    guard pending == nil, let presenter = UIApplication.shared.connectedScenes
      .compactMap({ $0 as? UIWindowScene }).first(where: { $0.activationState == .foregroundActive })?
      .windows.first(where: { $0.isKeyWindow })?.rootViewController,
      presenter.presentedViewController == nil else {
      reply(FlutterError(code: "busy", message: nil, details: nil))
      return
    }
    let controller: UIViewController
    switch action {
    case "file":
      let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.data], asCopy: false)
      picker.delegate = self
      controller = picker
    case "photo":
      var config = PHPickerConfiguration()
      config.filter = .images
      let picker = PHPickerViewController(configuration: config)
      picker.delegate = self
      controller = picker
    case "camera" where UIImagePickerController.isSourceTypeAvailable(.camera):
      let picker = UIImagePickerController()
      picker.sourceType = .camera
      picker.delegate = self
      controller = picker
    case "scan" where VNDocumentCameraViewController.isSupported:
      let scanner = VNDocumentCameraViewController()
      scanner.delegate = self
      controller = scanner
    default:
      reply(FlutterError(code: "unavailable", message: nil, details: nil))
      return
    }
    remaining = min(budget, 20 * 1024 * 1024)
    pending = reply
    controller.presentationController?.delegate = self
    presenter.present(controller, animated: true)
  }

  private func finish(_ value: Any?) {
    let reply = pending
    pending = nil
    reply?(value)
  }

  private func fail(_ code: String = "read") {
    finish(FlutterError(code: code, message: nil, details: nil))
  }

  private func deliver(_ bytes: Data?, name: String, type: UTType) {
    guard let bytes else { fail(); return }
    guard bytes.count <= remaining else { fail("size"); return }
    let safe = name.components(separatedBy: CharacterSet.controlCharacters.union(CharacterSet(charactersIn: "/\\\""))).joined(separator: "_")
    finish(["filename": safe, "mime": type.preferredMIMEType ?? "application/octet-stream",
            "bytes": FlutterStandardTypedData(bytes: bytes)])
  }

  func presentationControllerDidDismiss(_ presentationController: UIPresentationController) { finish(nil) }
  func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { finish(nil) }
  func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
    guard let url = urls.first else { finish(nil); return }
    let limit = remaining
    DispatchQueue.global(qos: .userInitiated).async {
      let scoped = url.startAccessingSecurityScopedResource()
      defer { if scoped { url.stopAccessingSecurityScopedResource() } }
      var content: Data?
      NSFileCoordinator().coordinate(readingItemAt: url, options: [], error: nil) { file in
        guard let handle = try? FileHandle(forReadingFrom: file) else { return }
        defer { try? handle.close() }
        do {
          var buffer = Data()
          while buffer.count <= limit {
            guard let part = try handle.read(upToCount: min(262144, limit + 1 - buffer.count)),
                  !part.isEmpty else { break }
            buffer.append(part)
          }
          content = buffer
        } catch { content = nil }
      }
      let bytes = content
      DispatchQueue.main.async {
        self.deliver(bytes, name: url.lastPathComponent, type: UTType(filenameExtension: url.pathExtension) ?? .data)
      }
    }
  }

  func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
    picker.dismiss(animated: true)
    guard let provider = results.first?.itemProvider else { finish(nil); return }
    guard let type = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: { $0.conforms(to: .image) }) else { fail(); return }
    let name = "Photo." + (type.preferredFilenameExtension ?? "img")
    provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { bytes, _ in
      DispatchQueue.main.async { self.deliver(bytes, name: name, type: type) }
    }
  }

  func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
    picker.dismiss(animated: true)
    finish(nil)
  }

  func imagePickerController(_ picker: UIImagePickerController,
                             didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
    picker.dismiss(animated: true)
    let photo = info[.originalImage] as? UIImage
    deliver(photo?.jpegData(compressionQuality: 0.88), name: "Photo.jpg", type: .jpeg)
  }

  func documentCameraViewControllerDidCancel(_ controller: VNDocumentCameraViewController) {
    controller.dismiss(animated: true)
    finish(nil)
  }

  func documentCameraViewController(_ controller: VNDocumentCameraViewController, didFailWithError error: Error) {
    controller.dismiss(animated: true)
    fail()
  }

  func documentCameraViewController(_ controller: VNDocumentCameraViewController, didFinishWith scan: VNDocumentCameraScan) {
    controller.dismiss(animated: true)
    let pdf = UIGraphicsPDFRenderer(bounds: .zero).pdfData { context in
      for index in 0..<scan.pageCount {
        autoreleasepool {
          let image = scan.imageOfPage(at: index)
          let bounds = CGRect(origin: .zero, size: image.size)
          context.beginPage(withBounds: bounds, pageInfo: [:])
          image.draw(in: bounds)
        }
      }
    }
    deliver(pdf, name: "Scan.pdf", type: .pdf)
  }
}
