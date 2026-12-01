// The translator Courly ships beside its executable.
//
// It runs Bergamot, the translation engine of Firefox, on models Courly
// downloads from Mozilla on demand: nothing leaves the machine. The app
// starts it once and keeps it running, so a model stays loaded between
// translations; it ends when its input closes, that is when the app quits.
//
// Requests and answers are framed text on standard input and output, so
// that no text ever needs escaping. A string is its length in bytes on a
// line, then exactly that many bytes.
//
// Request:
//   translate <id> <model count> <segment count>\n
//   then each model folder as a string (one, or two for a translation
//   through English), then each segment as a string.
//
// Answer:
//   ok <id> <segment count>\n then each translated segment as a string, or
//   error <id>\n then the message as a string.
//
// A model folder holds the files of one model and a config.yml naming
// them, written by the app.

#include <algorithm>
#include <cctype>
#include <condition_variable>
#include <cstddef>
#include <fstream>
#include <iostream>
#include <list>
#include <memory>
#include <mutex>
#include <sstream>
#include <stdexcept>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include "translator/parser.h"
#include "translator/response.h"
#include "translator/response_options.h"
#include "translator/service.h"

namespace {

using marian::bergamot::AsyncService;
using marian::bergamot::Response;
using marian::bergamot::ResponseOptions;
using marian::bergamot::TranslationModel;

/// Models kept loaded at once: a language pair and its way back, or the
/// two halves of a translation through English, with room to spare.
constexpr std::size_t kLoadedModels = 4;

bool readString(std::istream &in, std::string &out) {
  std::string line;
  if (!std::getline(in, line)) return false;
  std::size_t length = 0;
  try {
    length = std::stoul(line);
  } catch (...) {
    return false;
  }
  out.assign(length, '\0');
  return length == 0 || static_cast<bool>(in.read(out.data(), static_cast<std::streamsize>(length)));
}

void writeString(std::ostream &out, const std::string &text) { out << text.size() << '\n' << text; }

void answerError(const std::string &id, const std::string &message) {
  std::cout << "error " << id << '\n';
  writeString(std::cout, message);
  std::cout.flush();
}

/// Loaded models, the least recently used dropped first.
class Models {
 public:
  explicit Models(AsyncService &service) : service_(service) {}

  std::shared_ptr<TranslationModel> get(const std::string &folder) {
    for (auto it = loaded_.begin(); it != loaded_.end(); ++it) {
      if (it->first == folder) {
        loaded_.splice(loaded_.begin(), loaded_, it);
        return loaded_.front().second;
      }
    }
    // The engine aborts the whole process on a file it cannot open: a
    // folder removed meanwhile is told apart first.
    const std::string config = folder + "/config.yml";
    if (!std::ifstream(config).good()) throw std::runtime_error("no model in " + folder);
    auto options = marian::bergamot::parseOptionsFromFilePath(config);
    auto model = service_.createCompatibleModel(options);
    loaded_.emplace_front(folder, model);
    if (loaded_.size() > kLoadedModels) loaded_.pop_back();
    return model;
  }

 private:
  AsyncService &service_;
  std::list<std::pair<std::string, std::shared_ptr<TranslationModel>>> loaded_;
};

bool isBlank(const std::string &text) {
  return std::all_of(text.begin(), text.end(), [](unsigned char c) { return std::isspace(c) != 0; });
}

/// The engine trims what it translates: the spaces around a segment are
/// put back, so that the words of a mail do not run together.
std::string withSpacesOf(const std::string &original, const std::string &translated) {
  auto isSpace = [](unsigned char c) { return std::isspace(c) != 0; };
  auto first = std::find_if_not(original.begin(), original.end(), isSpace);
  auto last = std::find_if_not(original.rbegin(), original.rend(), isSpace).base();
  auto core = translated;
  auto coreFirst = std::find_if_not(core.begin(), core.end(), isSpace);
  auto coreLast = std::find_if_not(core.rbegin(), core.rend(), isSpace).base();
  core = coreFirst < coreLast ? std::string(coreFirst, coreLast) : std::string();
  return std::string(original.begin(), first) + core + std::string(last, original.end());
}

std::vector<std::string> translate(AsyncService &service, const std::vector<std::shared_ptr<TranslationModel>> &chain,
                                   const std::vector<std::string> &segments) {
  std::vector<std::string> translated(segments.size());
  std::mutex mutex;
  std::condition_variable done;
  std::size_t pending = 0;
  ResponseOptions options;
  for (std::size_t index = 0; index < segments.size(); ++index) {
    if (isBlank(segments[index])) {
      translated[index] = segments[index];
      continue;
    }
    {
      std::lock_guard<std::mutex> lock(mutex);
      ++pending;
    }
    auto callback = [&, index](Response &&response) {
      std::lock_guard<std::mutex> lock(mutex);
      translated[index] = withSpacesOf(segments[index], response.target.text);
      if (--pending == 0) done.notify_one();
    };
    std::string source = segments[index];
    if (chain.size() == 1) {
      service.translate(chain[0], std::move(source), callback, options);
    } else {
      service.pivot(chain[0], chain[1], std::move(source), callback, options);
    }
  }
  std::unique_lock<std::mutex> lock(mutex);
  done.wait(lock, [&] { return pending == 0; });
  return translated;
}

}  // namespace

int main() {
  std::ios::sync_with_stdio(false);
  AsyncService::Config config;
  // One worker: with several, the same sentence came back garbled now and
  // then on Apple silicon, and one is already fast enough for a mail.
  config.numWorkers = 1;
  config.logger.level = "off";
  AsyncService service(config);
  Models models(service);

  std::string header;
  while (std::getline(std::cin, header)) {
    if (header.empty()) continue;
    std::istringstream fields(header);
    std::string op;
    std::string id;
    std::size_t modelCount = 0;
    std::size_t segmentCount = 0;
    fields >> op >> id >> modelCount >> segmentCount;
    if (op != "translate" || id.empty()) {
      // The framing is lost: nothing after this line can be trusted.
      answerError(id.empty() ? "0" : id, "unreadable request: " + header);
      return 1;
    }
    std::vector<std::string> folders(modelCount);
    std::vector<std::string> segments(segmentCount);
    bool complete = true;
    for (auto &folder : folders) complete = complete && readString(std::cin, folder);
    for (auto &segment : segments) complete = complete && readString(std::cin, segment);
    if (!complete) {
      answerError(id, "the request ended early");
      return 1;
    }
    if (modelCount < 1 || modelCount > 2) {
      answerError(id, "a translation needs one model, or two through English");
      continue;
    }
    try {
      std::vector<std::shared_ptr<TranslationModel>> chain;
      for (const auto &folder : folders) chain.push_back(models.get(folder));
      auto translated = translate(service, chain, segments);
      std::cout << "ok " << id << ' ' << translated.size() << '\n';
      for (const auto &segment : translated) writeString(std::cout, segment);
      std::cout.flush();
    } catch (const std::exception &error) {
      answerError(id, error.what());
    }
  }
  return 0;
}
