import 'dart:convert';
import 'dart:io';

import 'package:material_ui/material_ui.dart';

final mailPreferences = MailPreferences();

class MailPreferences extends ChangeNotifier {
  File? _file;
  Map<String, dynamic> _values = {};

  ThemeMode get themeMode =>
      ThemeMode.values.byName(_values['themeMode'] ?? 'system');
  int get previewLines => _values['previewLines'] ?? 2;
  bool get blockRemoteImages => _values['blockRemoteImages'] ?? false;
  bool get lockScreenPreview =>
      _values['lockScreenPreview'] ??
      const bool.fromEnvironment('COURLY_PERSONAL_PREVIEW');
  bool get hideNotificationDetails =>
      _values['hideNotificationDetails'] ?? true;
  bool get swipeEnabled => _values['swipeEnabled'] ?? true;
  bool get signatureEnabled => _values['signatureEnabled'] ?? true;
  bool get appleContacts => _values['appleContacts'] ?? true;
  bool get microsoftContacts => _values['microsoftContacts'] ?? true;

  Future<void> init(String directory) async {
    final file = File('$directory/mail-preferences.json');
    if (_file?.path == file.path) return;
    final values = await file.exists()
        ? jsonDecode(await file.readAsString())
        : <String, dynamic>{};
    if (values is! Map<String, dynamic> ||
        !ThemeMode.values.any(
          (mode) => mode.name == (values['themeMode'] ?? 'system'),
        ) ||
        !const [0, 1, 2, 3].contains(values['previewLines'] ?? 2) ||
        (values['previewLines'] ?? 2) is! int ||
        [
          'blockRemoteImages',
          'lockScreenPreview',
          'hideNotificationDetails',
          'swipeEnabled',
          'signatureEnabled',
          'appleContacts',
          'microsoftContacts',
        ].any((key) => (values[key] ?? true) is! bool)) {
      throw const FormatException('mail-preferences.json');
    }
    _file = file;
    _values = values;
    notifyListeners();
  }

  Future<void> update({
    String? directory,
    ThemeMode? themeMode,
    int? previewLines,
    bool? blockRemoteImages,
    bool? lockScreenPreview,
    bool? hideNotificationDetails,
    bool? swipeEnabled,
    bool? signatureEnabled,
    bool? appleContacts,
    bool? microsoftContacts,
  }) async {
    if (previewLines != null) {
      RangeError.checkValueInInterval(previewLines, 0, 3);
    }
    if (directory != null) await init(directory);
    final next = {
      ..._values,
      'themeMode': (themeMode ?? this.themeMode).name,
      'previewLines': previewLines ?? this.previewLines,
      'blockRemoteImages': blockRemoteImages ?? this.blockRemoteImages,
      'lockScreenPreview': lockScreenPreview ?? this.lockScreenPreview,
      'hideNotificationDetails':
          hideNotificationDetails ?? this.hideNotificationDetails,
      'swipeEnabled': swipeEnabled ?? this.swipeEnabled,
      'signatureEnabled': signatureEnabled ?? this.signatureEnabled,
      'appleContacts': appleContacts ?? this.appleContacts,
      'microsoftContacts': microsoftContacts ?? this.microsoftContacts,
    };
    final file = _file;
    if (file != null) {
      final staging = File('${file.path}.new');
      await staging.writeAsString(jsonEncode(next), flush: true);
      await staging.rename(file.path);
    }
    _values = next;
    notifyListeners();
  }
}
