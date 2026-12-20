import 'package:courly_mobile/screens/inbox_screen.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/src/rust/frb_generated.dart';
import 'package:courly_mobile/theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _SwipeMailbox extends Fake implements RustLibApi {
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

void main() {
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
    final row = find.byKey(const ValueKey('thread-a-thread'));
    for (final expected in [true, false]) {
      await tester.drag(row, const Offset(250, 0));
      await tester.pumpAndSettle();
      expect(row, findsOneWidget);
      expect(mailbox.pinned, expected);
      expect(mailbox.trashed, isFalse);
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
