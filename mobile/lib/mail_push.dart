import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:courly_mobile/mail_chime.dart';
import 'package:courly_mobile/src/rust/api/push.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

enum PushState { idle, connecting, active, partial, denied, error, unsupported }

class MailPush extends ChangeNotifier {
  static final instance = MailPush();
  static const _channel = MethodChannel('courly/chime');
  static const _sandbox = bool.fromEnvironment('COURLY_SANDBOX_PUSH');
  static bool get supported => Platform.isIOS && _sandbox;
  PushState state = PushState.idle;
  int covered = 0;
  DateTime? _next;
  String? _accounts;
  bool _pending = false;
  bool _registered = false;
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
      final total = await pushAccountCount(dataDir: directory);
      if (total == 0 && !_registered) {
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
      final subscriptions = await syncPushSubscriptions(
        dataDir: directory,
        clientState: secret,
        enabled: true,
      );
      await _register(token, secret, sound, build, subscriptions);
      _registered = total > 0;
      covered = subscriptions.length;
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

  Future<void> _register(
    String token,
    String secret,
    bool sound,
    String build,
    List<String> subscriptions,
  ) async {
    final client = HttpClient()
      ..connectionTimeout = const Duration(seconds: 10);
    try {
      final request = await client.postUrl(
        Uri.https('relay.soflution.com', '/courly-notify/devices'),
      );
      request.followRedirects = false;
      request.headers.contentType = ContentType.json;
      request.headers.set('X-Courly-Build', build);
      request.add(
        utf8.encode(
          jsonEncode({
            'token': token,
            'secret': secret,
            'sound': sound,
            'enabled': subscriptions.isNotEmpty,
            'subscriptions': subscriptions,
          }),
        ),
      );
      final response = await request.close().timeout(
        const Duration(seconds: 12),
      );
      if (response.statusCode != 204) throw StateError('registration_failed');
      await response.drain<void>();
    } finally {
      client.close(force: true);
    }
  }
}
