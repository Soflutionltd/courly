import 'dart:convert';
import 'dart:io';

import 'package:courly_mobile/mail_preferences.dart';
import 'package:courly_mobile/screens/settings_screen.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart' show AccountSummary;
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  test(
    'preferences survive restart and retain a boolean signature flag',
    () async {
      final directory = await Directory.systemTemp.createTemp(
        'courly-settings',
      );
      addTearDown(() => directory.delete(recursive: true));
      final prefs = MailPreferences();
      await prefs.init(directory.path);
      expect(prefs.blockRemoteImages, isFalse);
      expect(prefs.signatureEnabled, isTrue);
      expect(prefs.hideNotificationDetails, isTrue);
      expect(prefs.lockScreenPreview, isFalse);
      expect(prefs.previewLines, 2);
      await prefs.update(
        lockScreenPreview: true,
        hideNotificationDetails: false,
        themeMode: ThemeMode.dark,
        previewLines: 0,
        blockRemoteImages: true,
        swipeEnabled: false,
        signatureEnabled: false,
        appleContacts: false,
        microsoftContacts: false,
      );
      final file = File('${directory.path}/mail-preferences.json');
      expect(
        jsonDecode(await file.readAsString())['signatureEnabled'],
        isFalse,
      );
      final restored = MailPreferences();
      await restored.init(directory.path);
      expect(restored.blockRemoteImages, isTrue);
      expect(restored.themeMode, ThemeMode.dark);
      expect(restored.previewLines, 0);
      expect(restored.signatureEnabled, isFalse);
      expect(restored.swipeEnabled, isFalse);
      expect(restored.appleContacts, isFalse);
      expect(restored.microsoftContacts, isFalse);
      expect(restored.hideNotificationDetails, isFalse);
      expect(restored.lockScreenPreview, isTrue);
      await expectLater(restored.update(previewLines: 4), throwsRangeError);
    },
  );

  testWidgets('settings work without arguments', (tester) async {
    await tester.pumpWidget(const MaterialApp(home: SettingsScreen()));
    expect(find.byKey(const Key('drawer-add-account')), findsOneWidget);
    expect(find.byKey(const Key('courly-privacy')), findsOneWidget);
  });

  testWidgets('French search ignores accents and accounts start collapsed', (
    tester,
  ) async {
    tester.platformDispatcher.localeTestValue = const Locale('fr');
    addTearDown(tester.platformDispatcher.clearLocaleTestValue);
    await tester.pumpWidget(
      const MaterialApp(
        home: SettingsScreen(
          accounts: [
            AccountSummary(
              id: 'personal',
              canSend: true,
              email: 'user@example.org',
              name: 'Test',
            ),
          ],
        ),
      ),
    );
    expect(find.text('user@example.org'), findsNothing);
    await tester.tap(find.text('Comptes'));
    await tester.pumpAndSettle();
    expect(find.text('user@example.org'), findsOneWidget);
    await tester.enterText(
      find.byKey(const Key('settings-search')),
      'reponses',
    );
    await tester.pumpAndSettle();
    expect(find.text('Réponses automatiques'), findsOneWidget);
    expect(find.text('Calendrier'), findsNothing);
  });
}
