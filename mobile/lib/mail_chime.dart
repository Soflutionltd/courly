import 'dart:io';

import 'package:flutter/services.dart';

class MailChime {
  static const _channel = MethodChannel('courly/chime');
  static bool get supported => Platform.isIOS;

  static Future<bool> enabled() async =>
      supported && await _channel.invokeMethod<bool>('enabled') == true;

  static Future<void> setEnabled(bool value) =>
      _channel.invokeMethod<void>('setEnabled', value);

  static Future<void> testNotification(bool french) =>
      _channel.invokeMethod<void>('testNotification', french);

  static Future<void> notificationSettings() =>
      _channel.invokeMethod<void>('notificationSettings');

  static Future<void> play() => _channel.invokeMethod<void>('play');
}
