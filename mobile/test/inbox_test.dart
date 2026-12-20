import 'dart:async';

import 'package:courly_mobile/screens/inbox_screen.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/src/rust/frb_generated.dart';
import 'package:courly_mobile/theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _Mailbox extends Fake implements RustLibApi {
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
