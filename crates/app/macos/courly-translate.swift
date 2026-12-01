// The translator Courly ships beside its executable on macOS.
//
// Apple's on-device translation is a Swift-only framework, so the app talks
// to this helper instead of linking it. The helper stays running for the
// life of the app: one JSON request per line on standard input, one JSON
// answer per line on standard output, each carrying the `id` of its
// request. Keeping it resident keeps each language pair's model loaded,
// which saves about a second on every translation after the first. It ends
// when its input closes, that is when the app quits. Nothing leaves the
// Mac. A helper that cannot start only takes translation away; the app
// itself never loads the framework.
//
// Requests:
//   {"id":1,"op":"detect","text":"...","target":"fr","ui":"fr"}
//   {"id":2,"op":"translate","source":"en","target":"fr","segments":["...", "..."]}
//   {"id":3,"op":"cancel","target":"","cancels":2}

import Foundation
import NaturalLanguage
import Translation

struct Request: Decodable {
    let id: Int
    let op: String
    let text: String?
    let source: String?
    let target: String
    let ui: String?
    let segments: [String]?
    let cancels: Int?
}

struct Detection: Encodable {
    let id: Int
    /// "installed", "supported" (the language pack is not downloaded),
    /// "unsupported", "same" (already in the target language), "unknown"
    /// (no language recognized with confidence) or "unsupported_os".
    let status: String
    let source: String?
    let sourceName: String?
    let targetName: String?

    enum CodingKeys: String, CodingKey {
        case id, status, source
        case sourceName = "source_name"
        case targetName = "target_name"
    }
}

struct Translated: Encodable {
    let id: Int
    let segments: [String]
}

struct Failure: Encodable {
    let id: Int
    let error: String
}

/// Below this, the recognizer is guessing: short or mixed text.
let minimumConfidence = 0.6

/// Answers go out one whole line at a time, whichever request finishes.
let output = DispatchQueue(label: "courly-translate.output")

func answer<T: Encodable>(_ value: T) {
    let data = (try? JSONEncoder().encode(value)) ?? Data("{\"error\":\"encoding\"}".utf8)
    output.sync {
        FileHandle.standardOutput.write(data + Data("\n".utf8))
    }
}

func languageName(_ code: String, in ui: String?) -> String? {
    let locale = Locale(identifier: ui ?? "en")
    return locale.localizedString(forIdentifier: code)
}

func detect(_ request: Request) async {
    let id = request.id
    guard let text = request.text, !text.isEmpty else {
        return answer(Detection(id: id, status: "unknown", source: nil, sourceName: nil, targetName: nil))
    }
    let recognizer = NLLanguageRecognizer()
    recognizer.processString(text)
    guard let dominant = recognizer.dominantLanguage,
        let confidence = recognizer.languageHypotheses(withMaximum: 1)[dominant],
        confidence >= minimumConfidence
    else {
        return answer(Detection(id: id, status: "unknown", source: nil, sourceName: nil, targetName: nil))
    }
    let code = dominant.rawValue
    let source = Locale.Language(identifier: code)
    let target = Locale.Language(identifier: request.target)
    let sourceName = languageName(code, in: request.ui)
    let targetName = languageName(request.target, in: request.ui)
    if source.languageCode == target.languageCode {
        return answer(Detection(id: id, status: "same", source: code, sourceName: sourceName, targetName: targetName))
    }
    guard #available(macOS 26.0, *) else {
        return answer(Detection(id: id, status: "unsupported_os", source: code, sourceName: sourceName, targetName: targetName))
    }
    let status: String
    switch await LanguageAvailability().status(from: source, to: target) {
    case .installed: status = "installed"
    case .supported: status = "supported"
    case .unsupported: status = "unsupported"
    @unknown default: status = "unsupported"
    }
    answer(Detection(id: id, status: status, source: code, sourceName: sourceName, targetName: targetName))
}

/// One session per language pair, kept for the next request, and one
/// translation at a time on each: a session is not shared by concurrent
/// requests.
actor Translators {
    /// Each a `TranslationSession`, which older systems do not have.
    private var sessions: [String: Any] = [:]
    private var queues: [String: Task<Void, Never>] = [:]

    @available(macOS 26.0, *)
    func run(source: String, target: String, requests: [TranslationSession.Request])
        async throws -> [TranslationSession.Response]
    {
        let key = "\(source)>\(target)"
        let session: TranslationSession
        if let kept = sessions[key] as? TranslationSession {
            session = kept
        } else {
            session = TranslationSession(
                installedSource: Locale.Language(identifier: source),
                target: Locale.Language(identifier: target))
            sessions[key] = session
        }
        let before = queues[key]
        let job = Task { () throws -> [TranslationSession.Response] in
            await before?.value
            try Task.checkCancellation()
            return try await session.translations(from: requests)
        }
        queues[key] = Task { _ = try? await job.value }
        return try await withTaskCancellationHandler {
            try await job.value
        } onCancel: {
            job.cancel()
        }
    }
}

func translate(_ request: Request) async {
    let id = request.id
    guard let segments = request.segments, let sourceCode = request.source else {
        return answer(Failure(id: id, error: "a translation needs its source language and its segments"))
    }
    guard #available(macOS 26.0, *) else {
        return answer(Failure(id: id, error: "translation needs macOS 26 or later"))
    }
    let requests = segments.enumerated().map { index, segment in
        TranslationSession.Request(sourceText: segment, clientIdentifier: String(index))
    }
    do {
        let responses = try await translators.run(
            source: sourceCode, target: request.target, requests: requests)
        var translated = segments
        for response in responses {
            if let identifier = response.clientIdentifier, let index = Int(identifier),
                translated.indices.contains(index)
            {
                translated[index] = response.targetText
            }
        }
        answer(Translated(id: id, segments: translated))
    } catch is CancellationError {
        answer(Failure(id: id, error: "cancelled"))
    } catch {
        answer(Failure(id: id, error: String(describing: error)))
    }
}

let translators = Translators()

/// The requests being worked on, by id, so that one can be cancelled.
let running = Running()

final class Running: @unchecked Sendable {
    private let lock = NSLock()
    private var tasks: [Int: Task<Void, Never>] = [:]

    func start(_ id: Int, _ work: @escaping @Sendable () async -> Void) {
        lock.lock()
        defer { lock.unlock() }
        tasks[id] = Task {
            await work()
            self.finish(id)
        }
    }

    func finish(_ id: Int) {
        lock.lock()
        defer { lock.unlock() }
        tasks[id] = nil
    }

    func cancel(_ id: Int) {
        lock.lock()
        defer { lock.unlock() }
        tasks[id]?.cancel()
    }
}

// Requests are read on their own thread; the translation framework expects
// a running main queue.
Thread.detachNewThread {
    while let line = readLine(strippingNewline: true) {
        guard !line.isEmpty else { continue }
        guard let request = try? JSONDecoder().decode(Request.self, from: Data(line.utf8)) else {
            answer(Failure(id: -1, error: "the request is not valid JSON"))
            continue
        }
        switch request.op {
        case "cancel":
            if let target = request.cancels { running.cancel(target) }
        case "detect":
            running.start(request.id) { await detect(request) }
        case "translate":
            running.start(request.id) { await translate(request) }
        default:
            answer(Failure(id: request.id, error: "unknown operation \(request.op)"))
        }
    }
    // The app closed its end: it quit.
    exit(0)
}
dispatchMain()
