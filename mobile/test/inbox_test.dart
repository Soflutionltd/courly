import 'dart:async';
import 'dart:io';

import 'package:courly_mobile/screens/inbox_screen.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/src/rust/frb_generated.dart';
import 'package:courly_mobile/theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _Mailbox extends Fake implements RustLibApi {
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
  }) async => [];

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
    isPinned: false,
  );
}

void main() {
  testWidgets(
    'drawer remembers independent sections and opens the right nested folder',
    (tester) async {
      final directory = Directory.systemTemp.createTempSync('courly-drawer-');
      addTearDown(() => directory.deleteSync(recursive: true));
      RustLib.initMock(api: _Mailbox());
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
          attempt < 60 && find.text('All accounts').evaluate().isEmpty;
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
      await tap(find.text('contact@example.org'));
      await tap(find.text('Folders'));
      await tap(find.byTooltip('Expand Work'));
      expect(find.text('7'), findsOneWidget);
      await tap(find.text('Invoices'));
      expect(find.text('a/leaf'), findsOneWidget);
      await open();
      expect(find.text('All accounts'), findsOneWidget);
      expect(find.byTooltip('Expand All accounts'), findsOneWidget);
      expect(find.byTooltip('Collapse Work'), findsOneWidget);
      await tap(find.byTooltip('Collapse Work'));
      expect(find.byTooltip('Expand Work'), findsOneWidget);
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
    await tester.enterText(find.byType(TextField), 'budget');
    await tester.pump(const Duration(milliseconds: 300));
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
    await tester.pumpWidget(const SizedBox.shrink());
  });
}
