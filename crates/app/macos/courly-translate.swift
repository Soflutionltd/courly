// The translator Courly ships beside its executable on macOS.
//
// Apple's on-device translation is a Swift-only framework, so the app talks
// to this helper instead of linking it: one JSON request on standard input,
// one JSON answer on standard output, then the process ends. Nothing leaves
// the Mac. A helper that cannot start only takes translation away; the app
// itself never loads the framework.
//
// Requests:
//   {"op":"detect","text":"...","target":"fr","ui":"fr"}
//   {"op":"translate","source":"en","target":"fr","segments":["...", "..."]}

import Foundation
import NaturalLanguage
import Translation

struct Request: Decodable {
    let op: String
    let text: String?
    let source: String?
    let target: String
    let ui: String?
    let segments: [String]?
}

struct Detection: Encodable {
    /// "installed", "supported" (the language pack is not downloaded),
    /// "unsupported", "same" (already in the target language), "unknown"
    /// (no language recognized with confidence) or "unsupported_os".
    let status: String
    let source: String?
    let sourceName: String?
    let targetName: String?

    enum CodingKeys: String, CodingKey {
        case status, source
        case sourceName = "source_name"
        case targetName = "target_name"
    }
}

struct Translated: Encodable {
    let segments: [String]
}

struct Failure: Encodable {
    let error: String
}

/// Below this, the recognizer is guessing: short or mixed text.
let minimumConfidence = 0.6

func answer<T: Encodable>(_ value: T) -> Never {
    let data = (try? JSONEncoder().encode(value)) ?? Data("{\"error\":\"encoding\"}".utf8)
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data("\n".utf8))
    exit(0)
}

func languageName(_ code: String, in ui: String?) -> String? {
    let locale = Locale(identifier: ui ?? "en")
    return locale.localizedString(forIdentifier: code)
}

func detect(_ request: Request) async -> Never {
    guard let text = request.text, !text.isEmpty else {
        answer(Detection(status: "unknown", source: nil, sourceName: nil, targetName: nil))
    }
    let recognizer = NLLanguageRecognizer()
    recognizer.processString(text)
    guard let dominant = recognizer.dominantLanguage,
        let confidence = recognizer.languageHypotheses(withMaximum: 1)[dominant],
        confidence >= minimumConfidence
    else {
        answer(Detection(status: "unknown", source: nil, sourceName: nil, targetName: nil))
    }
    let code = dominant.rawValue
    let source = Locale.Language(identifier: code)
    let target = Locale.Language(identifier: request.target)
    let sourceName = languageName(code, in: request.ui)
    let targetName = languageName(request.target, in: request.ui)
    if source.languageCode == target.languageCode {
        answer(Detection(status: "same", source: code, sourceName: sourceName, targetName: targetName))
    }
    guard #available(macOS 26.0, *) else {
        answer(Detection(status: "unsupported_os", source: code, sourceName: sourceName, targetName: targetName))
    }
    let status: String
    switch await LanguageAvailability().status(from: source, to: target) {
    case .installed: status = "installed"
    case .supported: status = "supported"
    case .unsupported: status = "unsupported"
    @unknown default: status = "unsupported"
    }
    answer(Detection(status: status, source: code, sourceName: sourceName, targetName: targetName))
}

func translate(_ request: Request) async -> Never {
    guard let segments = request.segments, let sourceCode = request.source else {
        answer(Failure(error: "a translation needs its source language and its segments"))
    }
    guard #available(macOS 26.0, *) else {
        answer(Failure(error: "translation needs macOS 26 or later"))
    }
    let session = TranslationSession(
        installedSource: Locale.Language(identifier: sourceCode),
        target: Locale.Language(identifier: request.target))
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
        answer(Translated(segments: translated))
    } catch {
        answer(Failure(error: String(describing: error)))
    }
}

let input = FileHandle.standardInput.readDataToEndOfFile()
guard let request = try? JSONDecoder().decode(Request.self, from: input) else {
    answer(Failure(error: "the request is not valid JSON"))
}

// The translation framework expects a running main queue.
Task {
    switch request.op {
    case "detect": await detect(request)
    case "translate": await translate(request)
    default: answer(Failure(error: "unknown operation \(request.op)"))
    }
}
dispatchMain()
