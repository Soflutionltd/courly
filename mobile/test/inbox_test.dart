import 'dart:async';
import 'dart:io';

import 'package:courly_mobile/main.dart';
import 'package:flutter/services.dart';
import 'package:courly_mobile/screens/inbox_screen.dart';
import 'package:courly_mobile/widgets/folder_drawer.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/src/rust/frb_generated.dart';
import 'package:courly_mobile/theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _Mailbox extends Fake implements RustLibApi {
  final refreshed = <String>[];
  Completer<void>? sync;
  final failures = <String, String>{};
  bool hasNewMessage = false;

  @override
  Future<void> crateApiEngineRefreshMailbox({required String accountId}) async {
    refreshed.add(accountId);
    if (failures[accountId] case final error?) throw error;
    if (sync != null) {
      await sync!.future;
      hasNewMessage = true;
    }
  }

  @override
  Future<List<AccountFolder>> crateApiMailboxAccountFolders({
    required String dataDir,
  }) async => const [
    AccountFolder(accountId: 'a', id: 'root', name: 'Work', unread: 0),
    AccountFolder(
      accountId: 'a',
      id: 'leaf',
      name: 'Invoices',
      parentId: 'root',
      unread: 7,
    ),
    AccountFolder(accountId: 'b', id: 'leaf', name: 'Invoices', unread: 2),
  ];

  @override
  Future<List<FolderUnread>> crateApiMailboxUnreadCounts({
    required String dataDir,
  }) async => const [FolderUnread(folder: MailFolder.inbox, unread: 9)];

  @override
  Future<List<ThreadSummary>> crateApiMailboxAccountFolderThreads({
    required String dataDir,
    required String accountId,
    required String folderId,
    required int limit,
  }) async => [message('$accountId/$folderId')];

  final delayed = Completer<List<ThreadSummary>>();
  final opened = <(String?, MailFolder)>[];
  final searches = <(String?, String)>[];

  @override
  Future<List<AccountSummary>> crateApiMailboxListAccounts({
    required String dataDir,
  }) async => const [
    AccountSummary(
      canSend: true,
      id: 'a',
      email: 'contact@example.org',
      name: 'Contact',
    ),
    AccountSummary(
      canSend: true,
      id: 'b',
      email: 'contact@example.net',
      name: 'Contact',
    ),
  ];

  @override
  Future<List<ThreadSummary>> crateApiMailboxFolderThreads({
    required String dataDir,
    String? accountId,
    required MailFolder folder,
    required int limit,
  }) async {
    opened.add((accountId, folder));
    if (hasNewMessage) return [message("Fresh mail")];
    return [];
  }

  @override
  Future<List<String>> crateApiMailboxSenderSuggestions({
    required String dataDir,
    String? accountId,
    required String query,
  }) async => query == 'cam' ? ['cam@example.org'] : [];

  @override
  Future<List<ThreadSummary>> crateApiMailboxMailFromSender({
    required String dataDir,
    String? accountId,
    required String sender,
    required int limit,
  }) async => sender == 'cam@example.org' && accountId == 'b'
      ? [message('Exact sender')]
      : [];

  @override
  Future<List<ThreadSummary>> crateApiMailboxSearchMail({
    required String dataDir,
    String? accountId,
    required String query,
    required int limit,
  }) {
    searches.add((accountId, query));
    if (query == 'jp@pi.invalid') return Future.value([]);
    if (accountId == 'a') return delayed.future;
    return Future.value([message('Current')]);
  }

  ThreadSummary message(String subject) => ThreadSummary(
    id: 'same',
    accountId: subject,
    subject: subject,
    snippet: 'Preview',
    sender: 'Camille',
    isRead: true,
    hasAttachments: false,
    isReplied: false,
    isPinned: false,
  );
}

void main() {
  testWidgets(
    'automatic sync stays quiet until repeated failures and resets after recovery',
    (tester) async {
      final mailbox = _Mailbox();
      mailbox.failures['a'] = 'sync_timeout';
      mailbox.failures['b'] = 'offline';
      RustLib.initMock(api: mailbox);
      addTearDown(RustLib.dispose);
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: const InboxScreen(dataDir: 'fake'),
        ),
      );
      await tester.pumpAndSettle();
      Future<void> resume() async {
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.inactive,
        );
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        );
        await tester.pumpAndSettle();
      }

      expect(find.byType(SnackBar), findsNothing);
      await resume();
      expect(find.byType(SnackBar), findsNothing);
      await resume();
      expect(
        find.textContaining('Sync incomplete for contact@example.net'),
        findsOneWidget,
      );
      expect(find.textContaining('contact@example.org'), findsNothing);
      expect(find.textContaining('Pull down'), findsNothing);
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      await resume();
      expect(find.byType(SnackBar), findsNothing);
      mailbox.failures.remove('b');
      await resume();
      mailbox.failures['b'] = 'offline';
      await resume();
      await resume();
      expect(find.byType(SnackBar), findsNothing);
      await resume();
      expect(
        find.textContaining('Sync incomplete for contact@example.net'),
        findsOneWidget,
      );
      expect(mailbox.refreshed.where((id) => id == 'a'), hasLength(8));
    },
  );

  testWidgets('all inboxes sync on launch and when the phone resumes', (
    tester,
  ) async {
    final mailbox = _Mailbox();
    RustLib.initMock(api: mailbox);
    addTearDown(RustLib.dispose);
    await tester.pumpWidget(
      MaterialApp(
        theme: CourlyTheme.light(),
        home: const InboxScreen(dataDir: 'fake'),
      ),
    );
    await tester.pumpAndSettle();
    expect(mailbox.refreshed, ['a', 'b']);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(mailbox.refreshed, ['a', 'b', 'a', 'b']);
  });

  testWidgets(
    'refresh waits for the selected mailbox and keeps cached mail on failure',
    (tester) async {
      final mailbox = _Mailbox();
      RustLib.initMock(api: mailbox);
      addTearDown(RustLib.dispose);
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: const InboxScreen(dataDir: 'fake', accountId: 'a'),
        ),
      );
      await tester.pumpAndSettle();
      expect(mailbox.refreshed, ['a']);
      final refresh = tester
          .widget<RefreshIndicator>(find.byType(RefreshIndicator))
          .onRefresh;
      mailbox.sync = Completer<void>();
      final waiting = refresh();
      final duplicate = refresh();
      await tester.pump();
      expect(mailbox.refreshed, ['a', 'a']);
      expect(find.text('Fresh mail'), findsNothing);
      mailbox.sync!.complete();
      await Future.wait([waiting, duplicate]);
      await tester.pumpAndSettle();
      expect(find.text('Fresh mail'), findsWidgets);
      mailbox.sync = Completer<void>();
      final retry = refresh();
      mailbox.sync!.completeError('offline');
      await retry;
      await tester.pumpAndSettle();
      expect(
        find.textContaining('Sync incomplete for contact@example.org'),
        findsOneWidget,
      );
      expect(find.text('Fresh mail'), findsWidgets);
    },
  );

  testWidgets(
    'contact access precedes inbox startup and denial keeps mail available',
    (tester) async {
      final mailbox = _Mailbox();
      RustLib.initMock(api: mailbox);
      addTearDown(RustLib.dispose);
      final answer = Completer<bool>();
      final requests = <String>[];
      const channel = MethodChannel('courly/contacts');
      final messenger = tester.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (call) {
        requests.add(call.method);
        return answer.future;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await tester.pumpWidget(CourlyApp(startEngine: () async => 'fake'));
      await tester.pump();
      expect(requests, isEmpty);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
      expect(requests, ['requestContactAccess']);
      expect(find.byType(InboxScreen), findsNothing);
      answer.complete(false);
      await tester.pumpAndSettle();
      expect(find.byType(InboxScreen), findsOneWidget);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
      expect(requests, hasLength(1));
    },
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
  );

  testWidgets(
    'drawer remembers independent sections and opens the right nested folder',
    (tester) async {
      final directory = Directory.systemTemp.createTempSync('courly-drawer-');
      addTearDown(() => directory.deleteSync(recursive: true));
      final mailbox = _Mailbox();
      RustLib.initMock(api: mailbox);
      addTearDown(RustLib.dispose);
      tester.view.physicalSize = const Size(375, 812);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: InboxScreen(dataDir: directory.path),
        ),
      );
      await tester.pumpAndSettle();
      Future<void> tap(Finder item) async {
        await tester.ensureVisible(item);
        await tester.tap(item);
        await tester.pumpAndSettle();
      }

      Future<void> open() async {
        await tap(find.byKey(const Key('open-menu')));
        for (
          var attempt = 0;
          attempt < 60 &&
              find
                      .descendant(
                        of: find.byType(FolderDrawer),
                        matching: find.byType(ListTile),
                      )
                      .evaluate()
                      .length <
                  2;
          attempt++
        ) {
          await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 10)),
          );
          await tester.pumpAndSettle();
        }
      }

      await open();
      expect(find.text('Outbox'), findsOneWidget);
      expect(find.text('9'), findsOneWidget);
      await tap(find.text('All accounts'));
      expect(find.text('Outbox'), findsNothing);
      expect(find.byIcon(LucideIcons.globe), findsOneWidget);
      expect(find.text('C1'), findsOneWidget);
      expect(find.text('C2'), findsOneWidget);
      final first = find.byKey(const ValueKey('scope-account:a'));
      final second = find.byKey(const ValueKey('scope-account:b'));
      await tap(first);
      expect(mailbox.opened.last, ('a', MailFolder.inbox));
      expect(find.text('All accounts'), findsNothing);
      expect(find.text('Outbox'), findsOneWidget);
      await tester.longPress(second);
      await tester.pumpAndSettle();
      expect(find.text('contact@example.net'), findsOneWidget);
      await tap(find.byTooltip('Home'));
      expect(find.byIcon(LucideIcons.house), findsOneWidget);
      expect(mailbox.opened.last, ('a', MailFolder.inbox));
      await tap(find.text('Folders'));
      await tap(find.byTooltip('Expand Work'));
      expect(find.text('7'), findsOneWidget);
      await tap(find.text('Invoices'));
      expect(find.text('a/leaf'), findsOneWidget);
      await open();
      expect(find.byIcon(LucideIcons.house), findsOneWidget);
      expect(find.byTooltip('Collapse Work'), findsOneWidget);
      await tap(second);
      expect(mailbox.opened.last, ('b', MailFolder.inbox));
      expect(find.text('Work'), findsNothing);
      await tap(find.text('Folders'));
      expect(find.text('2'), findsOneWidget);
      await tap(find.byKey(const ValueKey('scope-all')));
      expect(mailbox.opened.last, (null, MailFolder.inbox));
      expect(find.text('All accounts'), findsOneWidget);
      expect(find.byTooltip('Expand All accounts'), findsOneWidget);
      await tap(first);
      expect(find.byTooltip('Collapse Work'), findsOneWidget);
      await tap(find.byTooltip('Collapse Work'));
      expect(find.byTooltip('Expand Work'), findsOneWidget);
      await tap(find.text('Sent'));
      expect(mailbox.opened.last, ('a', MailFolder.sent));
      await tester.enterText(find.byType(TextField), 'budget');
      await tester.pump(const Duration(milliseconds: 300));
      expect(mailbox.searches.last, ('a', 'budget'));
      // A pending search keeps its progress indicator animated.
      await tester.tap(find.byKey(const Key('open-menu')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      for (
        var attempt = 0;
        attempt < 60 &&
            find.byTooltip('Collapse contact@example.org').evaluate().isEmpty;
        attempt++
      ) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await tester.pump();
      }
      await tester.tap(second);
      await tester.pumpAndSettle();
      expect(mailbox.searches.last, ('b', 'budget'));
      mailbox.delayed.complete([mailbox.message('Stale')]);
      await tester.pumpAndSettle();
      expect(find.text('Current'), findsOneWidget);
      expect(find.text('Stale'), findsNothing);
      expect(find.byTooltip('Collapse contact@example.net'), findsOneWidget);
      await tap(find.text('Sent'));
      expect(mailbox.opened.last, ('b', MailFolder.sent));
      await open();
      await tap(find.text('Settings'));
      expect(find.byKey(const Key('drawer-add-account')), findsOneWidget);
      expect(find.byKey(const Key('courly-privacy')), findsOneWidget);
      expect(find.text('Sent'), findsNothing);
      expect(find.text('Outbox'), findsNothing);
      expect(find.text('contact@example.net'), findsNothing);
      await tap(find.byKey(const Key('settings-back')));
      expect(mailbox.opened.last, ('b', MailFolder.sent));
      expect(find.text('Sent'), findsOneWidget);
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 50)),
      );
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('changing mailbox keeps the query and discards late results', (
    tester,
  ) async {
    final mailbox = _Mailbox();
    RustLib.initMock(api: mailbox);
    addTearDown(RustLib.dispose);
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      MaterialApp(
        theme: CourlyTheme.light(),
        home: const InboxScreen(dataDir: 'fake', accountId: 'a'),
      ),
    );
    await tester.pumpAndSettle();
    final searchCenter = tester.getCenter(find.byType(TextField)).dy;
    expect(tester.getCenter(find.text('Search')).dy, closeTo(searchCenter, 1));
    await tester.enterText(find.byType(TextField), 'budget');
    await tester.pump(const Duration(milliseconds: 300));
    expect(
      tester.getCenter(find.byType(EditableText)).dy,
      closeTo(searchCenter, 1),
    );
    await tester.pump(const Duration(milliseconds: 350));
    await tester.pump();
    expect(mailbox.searches, [('a', 'budget')]);
    await tester.tap(find.byType(PopupMenuButton<({String? id})>));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pump(const Duration(milliseconds: 150));
    final otherAccount = find
        .widgetWithText(
          CheckedPopupMenuItem<({String? id})>,
          'contact@example.net',
        )
        .hitTestable();
    expect(otherAccount, findsOneWidget);
    await tester.tap(otherAccount);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pump();
    expect(mailbox.searches, [('a', 'budget'), ('b', 'budget')]);
    mailbox.delayed.complete([mailbox.message('Stale')]);
    await tester.pump();
    expect(find.text('Current'), findsOneWidget);
    expect(find.text('Stale'), findsNothing);
    await tester.enterText(find.byType(TextField), 'jp@pi.invalid');
    await tester.testTextInput.receiveAction(TextInputAction.search);
    await tester.pumpAndSettle();
    expect(mailbox.searches.last, ('b', 'jp@pi.invalid'));
    expect(find.text('Current'), findsNothing);
    expect(find.text('No results'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'cam');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    await tester.tap(find.text('cam@example.org'));
    await tester.pumpAndSettle();
    expect(find.text('Exact sender'), findsOneWidget);
    expect(find.text('Current'), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });
}
