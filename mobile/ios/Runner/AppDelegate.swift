import AudioToolbox
import Contacts
import ContactsUI
import Flutter
import NaturalLanguage
import Translation
import UIKit

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    EmailPicker.register(with: engineBridge.applicationRegistrar.messenger())
    MailChime.register(with: engineBridge.applicationRegistrar.messenger())
    MailTranslator.register(with: engineBridge.applicationRegistrar.messenger())
  }
}

private final class EmailPicker: NSObject, CNContactPickerDelegate, UIAdaptivePresentationControllerDelegate {
  private var pending: FlutterResult?

  static func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "courly/contacts", binaryMessenger: messenger)
    let handler = EmailPicker()
    channel.setMethodCallHandler { call, result in
      guard call.method == "pickEmail" else {
        result(FlutterMethodNotImplemented)
        return
      }
      handler.present(result)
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

private enum MailChime {
  static func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "courly/chime", binaryMessenger: messenger)
    let key = "courly.foregroundChime"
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
