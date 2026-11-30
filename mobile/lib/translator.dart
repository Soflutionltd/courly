import 'package:courly_mobile/src/rust/api/translate.dart';
import 'package:flutter/services.dart';

/// What can be done about the language a mail is written in.
sealed class MailLanguage {
  const MailLanguage();
}

/// Written in [name] (shown to the reader), which the phone can translate
/// right away.
class TranslatableLanguage extends MailLanguage {
  const TranslatableLanguage({required this.code, required this.name});

  final String code;
  final String name;
}

/// Written in [name], which the phone could translate once the reader has
/// downloaded that language in the system settings.
class LanguageToDownload extends MailLanguage {
  const LanguageToDownload({required this.name});

  final String name;
}

/// Nothing to offer: already in the reader's language, not recognized, not
/// supported, or no translator on this phone.
class NoTranslation extends MailLanguage {
  const NoTranslation();
}

/// Translation of a mail on the phone, through the system's own engine:
/// nothing is sent anywhere. The native side is `MailTranslator` in
/// `ios/Runner/AppDelegate.swift`; the text is taken out of the mail and
/// put back by the Rust core, which keeps the layout.
class Translator {
  const Translator();

  static const _channel = MethodChannel('courly/translate');

  /// The language mails are translated into: the one of the interface.
  static const targetLanguage = 'fr';

  /// How much of a mail its language is recognized from.
  static const _sampleLength = 2000;

  /// Recognize the language the mail [html] is written in.
  Future<MailLanguage> detect(String html) async {
    final segments = await translatableSegments(html: html);
    if (segments.isEmpty) return const NoTranslation();
    final text = segments.join('\n');
    final sample = text.length > _sampleLength
        ? text.substring(0, _sampleLength)
        : text;
    final Map<Object?, Object?>? answer;
    try {
      answer = await _channel.invokeMapMethod<Object?, Object?>('detect', {
        'text': sample,
        'target': targetLanguage,
        'ui': targetLanguage,
      });
    } on MissingPluginException {
      // A platform without the native translator: nothing is offered.
      return const NoTranslation();
    }
    final code = answer?['source'];
    if (code is! String) return const NoTranslation();
    final named = answer?['source_name'];
    final name = named is String ? named : code;
    return switch (answer?['status']) {
      'installed' => TranslatableLanguage(code: code, name: name),
      'supported' => LanguageToDownload(name: name),
      _ => const NoTranslation(),
    };
  }

  /// The mail [html] with its text translated from [source], its markup
  /// untouched. Throws when the translation cannot be made.
  Future<String> translate(String html, String source) async {
    final segments = await translatableSegments(html: html);
    if (segments.isEmpty) {
      throw const TranslationFailure('le message ne contient pas de texte');
    }
    final List<String>? translated;
    try {
      translated = await _channel.invokeListMethod<String>('translate', {
        'source': source,
        'target': targetLanguage,
        'segments': segments,
      });
    } on PlatformException catch (error) {
      throw TranslationFailure(error.message ?? error.code);
    }
    if (translated == null) {
      throw const TranslationFailure('le traducteur n\'a rien renvoyé');
    }
    final document = await withTranslatedText(
      html: html,
      translated: translated,
    );
    if (document == null) {
      throw const TranslationFailure(
        'la traduction ne correspond pas au message',
      );
    }
    return document;
  }
}

/// Why a mail could not be translated.
class TranslationFailure implements Exception {
  const TranslationFailure(this.reason);

  final String reason;

  @override
  String toString() => reason;
}
