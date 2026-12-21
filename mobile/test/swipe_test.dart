import 'package:courly_mobile/widgets/mail_field.dart';
import 'package:courly_mobile/screens/inbox_screen.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/src/rust/frb_generated.dart';
import 'package:courly_mobile/theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _SwipeMailbox extends Fake implements RustLibApi {
  @override
  Future<void> crateApiEngineRefreshMailbox({
    required String accountId,
  }) async {}

  bool pinned = false;
  bool trashed = false;
  final actions = <String>[];

  @override
  Future<List<AccountSummary>> crateApiMailboxListAccounts({
    required String dataDir,
  }) async => const [
    AccountSummary(
      canSend: true,
      id: 'a',
      email: 'mail@example.org',
      name: 'Mail',
    ),
  ];

  @override
  Future<List<ThreadSummary>> crateApiMailboxFolderThreads({
    required String dataDir,
    String? accountId,
    required MailFolder folder,
    required int limit,
  }) async => [
    if (!trashed)
      ThreadSummary(
        id: 'thread',
        accountId: 'a',
        subject: 'Budget',
        sender: 'Camille',
        snippet: 'June',
        isReplied: false,
        isPinned: pinned,
        isRead: true,
        hasAttachments: false,
      ),
  ];

  @override
  Future<void> crateApiActionsSetThreadPinned({
    required String accountId,
    required String threadId,
    required bool pinned,
  }) async {
    actions.add('pin:$accountId:$threadId:$pinned');
    this.pinned = pinned;
  }

  @override
  Future<void> crateApiActionsTrashThread({
    required String accountId,
    required String threadId,
  }) async {
    actions.add('trash:$accountId:$threadId');
    trashed = true;
  }

  @override
  Future<void> crateApiActionsRestoreThreadToInbox({
    required String accountId,
    required String threadId,
    required bool fromTrash,
  }) async {
    actions.add('restore:$accountId:$threadId:$fromTrash');
    trashed = false;
  }
}

class _GroupedMailbox extends _SwipeMailbox {
  @override
  Future<List<ThreadSummary>> crateApiMailboxFolderThreads({
    required String dataDir,
    String? accountId,
    required MailFolder folder,
    required int limit,
  }) async {
    final now = DateTime.now();
    return [
      for (final offset in [0, 1, 2])
        ThreadSummary(
          id: 'row-$offset',
          accountId: 'a',
          subject: 'Note $offset',
          sender: 'Camille Martin',
          snippet: 'Notes',
          isReplied: offset == 1,
          isPinned: offset == 2,
          dateMs: DateTime(
            now.year,
            now.month,
            now.day - offset,
            10,
          ).millisecondsSinceEpoch,
          isRead: true,
          hasAttachments: false,
        ),
    ];
  }
}

void main() {
  testWidgets('pinned items precede dates and appear only once', (
    tester,
  ) async {
    RustLib.initMock(api: _GroupedMailbox());
    addTearDown(RustLib.dispose);
    await tester.pumpWidget(
      MaterialApp(
        theme: CourlyTheme.light(),
        home: const InboxScreen(dataDir: 'fake'),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('CM'), findsNWidgets(3));
    expect(find.bySemanticsLabel(RegExp('Replied')), findsOneWidget);
    final headings = [
      find.byKey(const Key('toggle-pinned')),
      find.text('Today'),
      find.text('Yesterday'),
    ];
    final positions = headings
        .map((item) => tester.getTopLeft(item).dy)
        .toList();
    expect(positions[0], lessThan(positions[1]));
    expect(positions[1], lessThan(positions[2]));
    await tester.tap(headings.first);
    await tester.pumpAndSettle();
    expect(find.text('CM'), findsNWidgets(2));
    expect(find.byKey(const ValueKey('thread-a-row-2')), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('right toggles pin in place, left trashes with undo', (
    tester,
  ) async {
    final mailbox = _SwipeMailbox();
    RustLib.initMock(api: mailbox);
    addTearDown(RustLib.dispose);
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      MaterialApp(
        theme: CourlyTheme.light(),
        home: const InboxScreen(dataDir: 'fake'),
      ),
    );
    await tester.pumpAndSettle();
    expect(tester.getSize(find.byType(MailField)), const Size(354, 48));
    final row = find.byKey(const ValueKey('thread-a-thread'));
    for (final expected in [true, false]) {
      await tester.drag(row, const Offset(250, 0));
      await tester.pumpAndSettle();
      expect(row, findsOneWidget);
      expect(mailbox.pinned, expected);
      expect(mailbox.trashed, isFalse);
      if (expected) {
        final toggle = find.byKey(const Key('toggle-pinned'));
        await tester.tap(toggle);
        await tester.pumpAndSettle();
        expect(row, findsNothing);
        expect(mailbox.pinned, isTrue);
        await tester.tap(toggle);
        await tester.pumpAndSettle();
        expect(row, findsOneWidget);
      }
    }
    await tester.drag(row, const Offset(-250, 0));
    await tester.pumpAndSettle();
    expect(row, findsNothing);
    expect(mailbox.trashed, isTrue);
    await tester.tap(find.byType(SnackBarAction));
    await tester.pumpAndSettle();
    expect(row, findsOneWidget);
    expect(mailbox.actions, [
      'pin:a:thread:true',
      'pin:a:thread:false',
      'trash:a:thread',
      'restore:a:thread:true',
    ]);
    await tester.pumpWidget(const SizedBox.shrink());
  });
}
