import 'package:courly_mobile/widgets/mail_field.dart';
import 'package:courly_mobile/widgets/message_card.dart';
import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:courly_mobile/screens/compose_screen.dart';
import 'package:courly_mobile/src/rust/api/compose.dart';
import 'package:courly_mobile/src/rust/api/contacts.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/src/rust/frb_generated.dart';
import 'package:courly_mobile/theme.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:webview_flutter/webview_flutter.dart';
import 'package:material_ui/material_ui.dart';

class _Composer extends Fake implements RustLibApi {
  OutgoingMail? mail;
  final previews = <String>[];
  bool previewHasCopies = false;
  bool changed = false;

  @override
  Future<SignaturePreview> crateApiComposePreviewSignature({
    required String dataDir,
    required String accountId,
    required ComposeMode mode,
    required List<String> to,
    required bool hasCopies,
  }) async {
    previewHasCopies = hasCopies;
    previews.add('$accountId/${to.join(",")}');
    return SignaturePreview(
      html: '',
      revision: changed ? 'updated' : accountId,
    );
  }

  final queries = <String>[];

  @override
  Future<List<MailboxContact>> crateApiContactsRecipientSuggestions({
    required String accountId,
    required String dataDir,
    required String query,
  }) async {
    if (query == 'j') {
      await Future<void>.delayed(const Duration(milliseconds: 450));
    }
    return switch (query) {
      'j' => const [MailboxContact(name: 'Jules', email: 'jules@example.org')],
      'jp@ex' => const [
        MailboxContact(name: 'Jean Petit', email: 'jp@example.org'),
      ],
      _ => [],
    };
  }

  @override
  Future<List<MailboxContact>> crateApiContactsMailboxContacts({
    required String dataDir,
    required String accountId,
    required String query,
  }) async {
    queries.add('$accountId/$query');
    if (query == 'new') {
      return const [
        MailboxContact(name: 'New work', email: 'new.work@example.org'),
        MailboxContact(name: 'New shared', email: 'NEW.SHARED@example.org'),
      ];
    }
    if (query == 'offline') throw Exception('contacts_unavailable');
    return query == 'sam'
        ? const [MailboxContact(name: 'Sam', email: 'sam@example.org')]
        : [];
  }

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
  Future<ComposeDraft> crateApiComposeComposeDraft({
    required String dataDir,
    required String accountId,
    required ComposeMode mode,
    ReplySource? replySource,
  }) async => ComposeDraft(
    accountId: 'a',
    fromEmail: 'contact@example.org',
    subject: '',
    to: replySource == null ? [] : ['sam@example.org'],
    cc: [],
    quotePreviewHtml: replySource == null ? '' : '<p>Earlier message</p>',
  );

  @override
  Future<void> crateApiComposeSendMail({
    required String dataDir,
    required OutgoingMail mail,
  }) async {
    if (changed && mail.signatureRevision != 'updated') {
      throw 'signature_changed';
    }
    this.mail = mail;
  }
}

void main() {
  testWidgets(
    'iOS shows both address books together, deduplicates addresses and survives a provider error',
    (tester) async {
      final composer = _Composer();
      RustLib.initMock(api: composer);
      addTearDown(RustLib.dispose);
      const channel = MethodChannel('courly/contacts');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'listEmails');
        if (call.arguments == 'offline') {
          return [
            {'name': 'Offline', 'email': 'offline@example.org'},
          ];
        }
        if (call.arguments == 'sam') {
          throw PlatformException(code: 'contacts_denied');
        }
        return [
          {'name': 'New device', 'email': 'device@example.org'},
          {'name': 'New shared', 'email': ' new.shared@example.org '},
          {'name': 'Phone only', 'email': ''},
        ];
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: const ComposeScreen(
            dataDir: 'fake',
            mode: ComposeMode.new_,
            accountId: 'a',
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('to-contacts')));
      await tester.pumpAndSettle();
      expect(find.text('New device'), findsOneWidget);
      expect(find.text('Phone only'), findsNothing);
      final field = find.widgetWithText(TextField, 'Name or email');
      Future<void> search(String term) async {
        await tester.enterText(field, term);
        await tester.pump(const Duration(milliseconds: 300));
        await tester.pumpAndSettle();
      }

      await search('new');
      expect(find.text('New shared'), findsOneWidget);
      expect(find.text('New work'), findsOneWidget);
      expect(find.text('New device'), findsOneWidget);
      await search('offline');
      expect(find.text('offline@example.org'), findsOneWidget);
      await search('sam');
      expect(find.text('sam@example.org'), findsOneWidget);
      await tester.tap(find.text('sam@example.org'));
      await tester.pumpAndSettle();
      expect(find.text('sam@example.org'), findsOneWidget);
      expect(composer.mail, isNull);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
  );

  for (final mode in [ComposeMode.reply, ComposeMode.replyAll]) {
    testWidgets('$mode collapses history below the reply body', (tester) async {
      final composer = _Composer();
      RustLib.initMock(api: composer);
      addTearDown(RustLib.dispose);
      const source = ReplySource(
        accountId: 'a',
        threadId: 'thread',
        messageId: 'original',
        utcOffsetMinutes: 0,
      );
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: ComposeScreen(
            dataDir: 'fake',
            mode: mode,
            accountId: 'a',
            replySource: source,
            historyAttachments: attachmentsByMessage([
              for (final (index, owner) in ['mine', 'original', 'mine'].indexed)
                AttachmentView(
                  id: 'file-$index',
                  messageId: owner,
                  filename: '$owner.pdf',
                  mimeType: 'application/pdf',
                  size: 1024,
                ),
            ]),
            history: [
              for (final id in ['first', 'mine', 'original'])
                MessageView(
                  id: id,
                  sender: id == 'mine' ? 'Contact' : 'Sam',
                  senderAddress: id == 'mine'
                      ? 'contact@example.org'
                      : 'sam@example.org',
                  recipients: const [],
                  dateMs: 1000,
                  isRead: true,
                  isStarred: false,
                  isOwnMessage: id == 'mine',
                  preview: 'Preview $id',
                  html: '<p>$id</p>',
                ),
            ],
          ),
        ),
      );
      await tester.pumpAndSettle();
      final cards = find.byType(MessageCard);
      expect(find.text('Previous message'), findsNothing);
      expect(find.byIcon(LucideIcons.paperclip), findsNWidgets(2));
      expect(find.text('mine.pdf'), findsNothing);
      expect(find.text('original.pdf'), findsNothing);
      for (final card in tester.widgetList<MessageCard>(cards)) {
        expect(
          card.attachments.map((file) => file.messageId),
          List.filled(switch (card.message.id) {
            'mine' => 2,
            'original' => 1,
            _ => 0,
          }, card.message.id),
        );
      }
      expect(find.byType(MessageCardFrame), findsNWidgets(4));
      expect(
        tester.widgetList<MessageCard>(cards).map((card) => card.message.id),
        ['original', 'mine', 'first'],
      );
      expect(
        find.descendant(
          of: cards,
          matching: find.byIcon(LucideIcons.chevronDown),
        ),
        findsNWidgets(3),
      );
      expect(find.byType(WebViewWidget), findsNothing);
      final body = find.byKey(const Key('body-field'));
      expect(tester.widget<TextField>(body).minLines, 2);
      expect(
        tester.getTopLeft(cards.first).dy,
        greaterThan(tester.getBottomLeft(body).dy),
      );
      await tester.enterText(body, 'Reply text');
      await tester.tap(find.byIcon(LucideIcons.send));
      await tester.pumpAndSettle();
      expect(composer.mail?.replySource, source);
      expect(composer.mail?.bodyText, 'Reply text');
      expect(tester.takeException(), isNull);
    });
  }

  testWidgets('recipient labels scroll on one line and open the full address', (
    tester,
  ) async {
    final composer = _Composer();
    RustLib.initMock(api: composer);
    addTearDown(RustLib.dispose);
    tester.view.physicalSize = const Size(375, 812);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    await tester.pumpWidget(
      MaterialApp(
        theme: CourlyTheme.light(),
        home: const ComposeScreen(
          dataDir: 'fake',
          mode: ComposeMode.new_,
          accountId: 'a',
        ),
      ),
    );
    await tester.pumpAndSettle();
    const first = 'long.address.for.a.recipient@example.org';
    const last = 'other.recipient@example.net';
    final input = find.byKey(const Key('to-field'));
    await tester.enterText(input, '$first, $last');
    await tester.enterText(find.byKey(const Key('subject-field')), 'Subject');
    await tester.pumpAndSettle();
    expect(tester.getSize(find.byType(MailField).at(1)).height, 48);
    expect(tester.widget<Text>(find.text(first)).maxLines, 1);
    expect(
      tester.getTopLeft(find.text(first)).dy,
      tester.getTopLeft(find.text(last)).dy,
    );
    await tester.tap(find.text(first));
    await tester.pumpAndSettle();
    expect(find.byType(SelectableText), findsOneWidget);
    expect(
      tester.widget<SelectableText>(find.byType(SelectableText)).data,
      first,
    );
    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();
    await tester.drag(find.text(first), const Offset(-240, 0));
    await tester.pumpAndSettle();
    await tester.tap(find.text(last));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove'));
    await tester.pumpAndSettle();
    expect(find.text(last), findsNothing);
    await tester.tap(find.text(first));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Edit'));
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(input).controller!.text, first);
    await tester.enterText(input, 'new@example.org');
    await tester.enterText(find.byKey(const Key('body-field')), 'Hello');
    await tester.pumpAndSettle();
    await tester.tap(find.byIcon(LucideIcons.send));
    await tester.pumpAndSettle();
    expect(composer.mail?.to, ['new@example.org']);
  });

  testWidgets(
    'a signature updated during composition keeps the draft for review',
    (tester) async {
      final composer = _Composer();
      RustLib.initMock(api: composer);
      addTearDown(RustLib.dispose);
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: const ComposeScreen(
            dataDir: 'fake',
            mode: ComposeMode.new_,
            accountId: 'a',
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byKey(const Key('to-field')),
        'cam@example.net',
      );
      await tester.enterText(find.byKey(const Key('body-field')), 'Still here');
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pumpAndSettle();
      composer.changed = true;
      await tester.tap(find.byIcon(LucideIcons.send));
      await tester.pumpAndSettle();
      expect(composer.mail, isNull);
      expect(find.text('Still here'), findsOneWidget);
      expect(find.textContaining('Signature changed'), findsOneWidget);
      await tester.tap(find.byIcon(LucideIcons.send));
      await tester.pumpAndSettle();
      expect(composer.mail?.signatureRevision, 'updated');
      expect(composer.mail?.bodyText, 'Still here');
    },
  );
  testWidgets(
    'compact fields and selected attachment reach the outgoing message',
    (tester) async {
      final composer = _Composer();
      RustLib.initMock(api: composer);
      addTearDown(RustLib.dispose);
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      const channel = MethodChannel('courly/attachments');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'file');
        return {
          'filename': 'Invoice.pdf',
          'mime': 'application/pdf',
          'bytes': Uint8List.fromList([1, 2, 3]),
        };
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: const ComposeScreen(
            dataDir: 'fake',
            mode: ComposeMode.new_,
            accountId: 'a',
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.byType(MailField), findsNWidgets(3));
      for (final field in find.byType(MailField).evaluate()) {
        expect(field.size, const Size(354, 48));
      }
      await tester.enterText(
        find.byKey(const Key('to-field')),
        'cam@example.net',
      );
      await tester.enterText(find.byKey(const Key('subject-field')), 'Invoice');
      await tester.enterText(find.byKey(const Key('body-field')), 'Here it is');
      await tester.tap(find.byKey(const Key('attach-file')));
      await tester.pumpAndSettle();
      expect(find.text('Invoice.pdf'), findsOneWidget);
      await tester.tap(find.byIcon(LucideIcons.send));
      await tester.pumpAndSettle();
      expect(composer.mail?.files?.single.bytes, [1, 2, 3]);
      expect(composer.mail?.files?.single.filename, 'Invoice.pdf');
    },
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
  );

  testWidgets(
    'suggests new Apple and Microsoft contacts without mail history',
    (tester) async {
      final composer = _Composer();
      RustLib.initMock(api: composer);
      addTearDown(RustLib.dispose);
      const channel = MethodChannel('courly/contacts');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      var granted = false;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'requestContactAccess') {
          granted = true;
          return true;
        }
        expect(call.method, 'suggestEmails');
        if (!granted) throw PlatformException(code: 'needs_access');
        if (call.arguments == 'offline') {
          return [
            {'name': 'Offline', 'email': 'offline@example.org'},
          ];
        }
        return [
          {'name': 'New device', 'email': 'new.device@example.org'},
          {'name': 'New shared', 'email': 'new.shared@example.org'},
        ];
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: const ComposeScreen(
            dataDir: 'fake',
            mode: ComposeMode.new_,
            accountId: 'a',
          ),
        ),
      );
      await tester.pumpAndSettle();
      final field = find.byKey(const Key('to-field'));
      await tester.enterText(field, 'new');
      await tester.pump(const Duration(milliseconds: 160));
      await tester.pumpAndSettle();
      expect(granted, isFalse);
      expect(find.text('New work'), findsOneWidget);
      expect(find.text('New device'), findsNothing);
      await tester.tap(find.text('Include Apple contacts'));
      await tester.pump(const Duration(milliseconds: 160));
      await tester.pumpAndSettle();
      expect(granted, isTrue);
      expect(find.text('New device'), findsOneWidget);
      expect(find.text('New work'), findsOneWidget);
      expect(find.text('New shared'), findsOneWidget);
      expect(composer.queries, contains('a/new'));
      await tester.tap(find.text('New work'));
      await tester.pumpAndSettle();
      expect(
        tester.widget<TextField>(field).controller!.text,
        'new.work@example.org, ',
      );
      await tester.enterText(field, 'offline');
      await tester.pump(const Duration(milliseconds: 160));
      await tester.pumpAndSettle();
      expect(find.text('Offline'), findsOneWidget);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
  );

  testWidgets(
    'typing completes only the active address and discards stale results',
    (tester) async {
      RustLib.initMock(api: _Composer());
      addTearDown(RustLib.dispose);
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: const ComposeScreen(
            dataDir: 'fake',
            mode: ComposeMode.new_,
            accountId: 'a',
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('show-copies')));
      await tester.pumpAndSettle();
      for (final key in ['to', 'cc', 'bcc']) {
        final field = find.byKey(Key('$key-field'));
        await tester.enterText(field, 'cam@example.net, j');
        await tester.pump(const Duration(milliseconds: 160));
        await tester.enterText(field, 'cam@example.net, jp@ex');
        await tester.pump(const Duration(milliseconds: 160));
        await tester.pump(const Duration(milliseconds: 500));
        expect(find.text('Jules'), findsNothing);
        expect(find.text('Jean Petit'), findsOneWidget);
        await tester.ensureVisible(find.text('jp@example.org'));
        await tester.tap(find.text('jp@example.org'));
        await tester.pumpAndSettle();
        expect(
          tester.widget<TextField>(field).controller!.text,
          'cam@example.net, jp@example.org, ',
        );
        expect(find.text('Jean Petit'), findsNothing);
        await tester.enterText(field, '');
      }
    },
  );

  testWidgets(
    'a different sender keeps the draft and adds only the selected contact',
    (tester) async {
      final composer = _Composer();
      RustLib.initMock(api: composer);
      addTearDown(RustLib.dispose);
      tester.view.physicalSize = const Size(375, 812);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      const channel = MethodChannel('courly/contacts');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'pickEmail');
        return 'alex@example.org';
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await tester.pumpWidget(
        MaterialApp(
          theme: CourlyTheme.light(),
          home: const ComposeScreen(
            dataDir: 'fake',
            mode: ComposeMode.new_,
            accountId: 'a',
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byKey(const Key('to-field')),
        'cam@example.net',
      );
      await tester.enterText(find.byKey(const Key('subject-field')), 'Lunch');
      await tester.enterText(find.byKey(const Key('body-field')), 'Tomorrow?');
      await tester.tap(find.byKey(const Key('change-sender')));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byKey(const Key('sender-filter')),
        'contact@example.n',
      );
      await tester.pumpAndSettle();
      expect(find.text('contact@example.org'), findsOneWidget);
      await tester.tap(find.text('contact@example.net'));
      await tester.pumpAndSettle();
      expect(find.text('contact@example.org'), findsNothing);
      expect(find.text('contact@example.net'), findsOneWidget);
      await tester.tap(find.byKey(const Key('show-copies')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('cc-contacts')));
      await tester.pumpAndSettle();
      expect(find.text('Microsoft'), findsOneWidget);
      expect(find.text('contact@example.net'), findsNWidgets(2));
      await tester.tap(find.text('Device contacts'));
      await tester.pumpAndSettle();
      expect(find.text('alex@example.org'), findsOneWidget);
      expect(find.text('cam@example.net'), findsOneWidget);
      expect(find.text('Lunch'), findsOneWidget);
      expect(find.text('Tomorrow?'), findsOneWidget);
      await tester.tap(find.byKey(const Key('to-contacts')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Microsoft'));
      await tester.pumpAndSettle();
      expect(find.text('No results'), findsOneWidget);
      await tester.enterText(
        find.widgetWithText(TextField, 'Name or email'),
        'sam',
      );
      await tester.pump(const Duration(milliseconds: 300));
      await tester.pumpAndSettle();
      expect(composer.queries, ['b/', 'b/sam']);
      await tester.tap(find.text('sam@example.org'));
      await tester.pumpAndSettle();
      await tester.tap(find.byIcon(LucideIcons.send));
      await tester.pumpAndSettle();
      expect(composer.mail?.accountId, 'b');
      expect(composer.previews.first, 'a/');
      expect(composer.previews.last, 'b/cam@example.net,sam@example.org');
      expect(composer.previewHasCopies, isTrue);
      expect(composer.mail?.signatureRevision, 'b');
      expect(composer.mail?.cc, ['alex@example.org']);
      expect(composer.mail?.to, ['cam@example.net', 'sam@example.org']);
      expect(composer.mail?.subject, 'Lunch');
      expect(composer.mail?.bodyText, 'Tomorrow?');
    },
  );
}
