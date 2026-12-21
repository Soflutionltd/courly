import 'dart:async';
import 'dart:io';

import 'package:courly_mobile/mail_chime.dart';
import 'package:courly_mobile/mail_preferences.dart';
import 'package:courly_mobile/src/rust/api/push.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

enum PushState { idle, connecting, active, partial, denied, error, unsupported }

class MailPush extends ChangeNotifier {
  static final instance = MailPush();
  static const _channel = MethodChannel('courly/chime');
  static const _sandbox = bool.fromEnvironment('COURLY_SANDBOX_PUSH');
  static bool get supported =>
      Platform.isIOS &&
      _sandbox &&
      const bool.fromEnvironment('COURLY_PRIVATE_RELAY');
  PushState state = PushState.idle;
  int covered = 0;
  DateTime? _next;
  String? _accounts;
  bool _pending = false;
  static const _delegateMicrosoft = bool.fromEnvironment(
    'COURLY_DELEGATE_MICROSOFT',
  );
  static bool get previewSupported => supported && _delegateMicrosoft;
  bool _again = false;

  Future<void> refresh(
    String directory,
    Iterable<String> ids, {
    bool force = false,
  }) async {
    if (!supported) return;
    final accounts = ids.join('\n');
    if (!force &&
        accounts == _accounts &&
        (_next?.isAfter(DateTime.now()) ?? false)) {
      return;
    }
    _accounts = accounts;
    if (_pending) {
      _again = _again || force;
      return;
    }
    _pending = true;
    _next = DateTime.now().add(const Duration(minutes: 5));
    state = PushState.connecting;
    notifyListeners();
    try {
      await configurePreviews(
        dataDir: directory,
        enabled: previewSupported && mailPreferences.lockScreenPreview,
      );
      final total = await pushAccountCount(dataDir: directory);
      if (total == 0) {
        await _channel.invokeMethod<void>('stopPush');
        covered = 0;
        state = PushState.unsupported;
        return;
      }
      final values = await _channel.invokeMapMethod<String, String>(
        'registerPush',
      );
      final token = values?['token'];
      final secret = values?['secret'];
      final build = values?['build'];
      if (token == null || secret == null || build == null) {
        throw StateError('push_unavailable');
      }
      final sound = await MailChime.enabled();
      var subscriptions = <String>[];
      if (!_delegateMicrosoft) {
        try {
          subscriptions = await syncPushSubscriptions(
            dataDir: directory,
            clientState: secret,
            enabled: true,
          );
        } catch (_) {
          // A Graph outage must not prevent IMAP registration.
          if (_accounts != accounts) return;
        }
      }
      for (var attempt = 0; attempt < 6; attempt++) {
        final (active, pending) = await registerMonitors(
          dataDir: directory,
          clientState: secret,
          deviceToken: token,
          profile: build,
          sound: sound,
          subscriptions: subscriptions,
          delegateMicrosoft: _delegateMicrosoft,
          preview: previewSupported && mailPreferences.lockScreenPreview,
        );
        covered = active;
        if (pending == 0 || _again || _accounts != accounts || attempt == 5) {
          break;
        }
        await Future<void>.delayed(const Duration(seconds: 2));
      }
      state = total == 0
          ? PushState.unsupported
          : covered == total
          ? PushState.active
          : PushState.partial;
      if (state == PushState.active) {
        _next = DateTime.now().add(const Duration(hours: 12));
      }
    } on PlatformException catch (error) {
      state = error.code == 'denied' ? PushState.denied : PushState.error;
      if (state == PushState.denied) {
        try {
          await _channel.invokeMethod<void>('stopPush');
        } catch (_) {
          state = PushState.error;
        }
      }
    } catch (_) {
      state = PushState.error;
    } finally {
      _pending = false;
      notifyListeners();
      if (_again || _accounts != accounts) {
        _again = false;
        unawaited(refresh(directory, _accounts!.split('\n'), force: true));
      }
    }
  }
}
