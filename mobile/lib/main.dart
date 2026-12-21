import 'dart:async';

import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform;
import 'package:flutter/services.dart' show MethodChannel, PlatformException;
import 'package:courly_mobile/mail_preferences.dart';
import 'package:courly_mobile/screens/inbox_screen.dart';
import 'package:courly_mobile/src/rust/api/engine.dart';
import 'package:courly_mobile/src/rust/frb_generated.dart';
import 'package:courly_mobile/theme.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

Future<void> main() async {
  await RustLib.init();
  runApp(const CourlyApp());
}

/// The app's private support folder, where the Courly engine keeps its
/// database, its key and its stores.
Future<String> deviceDataDir() async {
  final supportDirectory = await getApplicationSupportDirectory();
  await supportDirectory.create(recursive: true);
  return supportDirectory.path;
}

/// Starts the Courly engine on the device data folder and returns it.
Future<String> startDeviceEngine() async {
  final dataDir = await deviceDataDir();
  await mailPreferences.init(dataDir);
  await startEngine(dataDir: dataDir);
  return dataDir;
}

class CourlyApp extends StatelessWidget {
  const CourlyApp({super.key, this.startEngine = startDeviceEngine});

  final Future<String> Function() startEngine;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: mailPreferences,
      builder: (context, child) => MaterialApp(
        themeMode: mailPreferences.themeMode,
        debugShowCheckedModeBanner: false,
        title: 'Courly',
        theme: CourlyTheme.light(),
        darkTheme: CourlyTheme.dark(),
        home: child,
      ),
      child: _EngineGate(startEngine: startEngine),
    );
  }
}

/// Shows the inbox once the engine has booted, or why it could not.
class _EngineGate extends StatefulWidget {
  const _EngineGate({required this.startEngine});

  final Future<String> Function() startEngine;

  @override
  State<_EngineGate> createState() => _EngineGateState();
}

class _EngineGateState extends State<_EngineGate> {
  late final Future<String> _dataDir = _start();
  AppLifecycleListener? _listener;
  final _active = Completer<void>();

  Future<String> _start() async {
    final directory = await widget.startEngine();
    if (!mounted ||
        defaultTargetPlatform != TargetPlatform.iOS ||
        !mailPreferences.appleContacts) {
      return directory;
    }
    // Serialize system prompts before the inbox starts notification setup.
    if (WidgetsBinding.instance.lifecycleState != AppLifecycleState.resumed) {
      _listener = AppLifecycleListener(
        onResume: () {
          if (!_active.isCompleted) _active.complete();
        },
      );
      await _active.future;
      if (!mounted) return directory;
      _listener?.dispose();
      _listener = null;
    }
    try {
      await const MethodChannel('courly/contacts')
          .invokeMethod<bool>('requestContactAccess');
    } on PlatformException {
      // Contacts are optional. The composer can ask again on a system error.
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              View.of(context).platformDispatcher.locale.languageCode == 'fr'
                  ? 'Accès aux contacts temporairement indisponible.'
                  : 'Contact access is temporarily unavailable.',
            ),
          ),
        );
      }
    }
    return directory;
  }

  @override
  void dispose() {
    _listener?.dispose();
    if (!_active.isCompleted) _active.complete();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return FutureBuilder<String>(
      future: _dataDir,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return Scaffold(
            body: Center(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: Text(
                  View.of(context).platformDispatcher.locale.languageCode ==
                          'fr'
                      ? 'Le moteur Courly n\'a pas démarré : ${snapshot.error}'
                      : 'Courly could not start: ${snapshot.error}',
                  key: const Key('engine-error'),
                  textAlign: TextAlign.center,
                ),
              ),
            ),
          );
        }
        final dataDir = snapshot.data;
        if (dataDir == null) {
          return const Scaffold(
            body: Center(child: CircularProgressIndicator()),
          );
        }
        return InboxScreen(dataDir: dataDir);
      },
    );
  }
}
