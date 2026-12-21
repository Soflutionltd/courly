import 'dart:async';

import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:courly_mobile/src/rust/frb_generated.dart';
import 'package:courly_mobile/widgets/attachment_row.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _Files extends Fake implements RustLibApi {
  final requests = <(String, String, String)>[];
  bool failSecond = false;
  final first = Completer<String>();
  @override
  Future<String> crateApiThreadFetchAttachment({
    required String accountId,
    required String messageId,
    required String attachmentId,
  }) async {
    requests.add((accountId, messageId, attachmentId));
    if (failSecond && requests.length == 2) throw Exception("offline");
    return requests.length == 1 ? first.future : 'attachment_fetch_tmp/second';
  }
}

void main() {
  const channel = MethodChannel('courly/attachmentViewer');
  late _Files files;
  final calls = <MethodCall>[];
  Future<void> start(WidgetTester tester) async {
    files = _Files();
    RustLib.initMock(api: files);
    addTearDown(RustLib.dispose);
    final messenger = tester.binding.defaultBinaryMessenger;
    calls.clear();
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: AttachmentRow(
            accountId: 'source',
            file: AttachmentView(
              id: 'file',
              messageId: 'message',
              filename: 'notes.pdf',
              mimeType: 'application/pdf',
            ),
          ),
        ),
      ),
    );
  }

  testWidgets(
    'one preview request on double tap, then save and share separately',
    (tester) async {
      await start(tester);
      await tester.tap(find.text('notes.pdf'));
      await tester.tap(find.text('notes.pdf'));
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(files.requests, [('source', 'message', 'file')]);
      files.first.complete('attachment_fetch_tmp/first');
      await tester.pumpAndSettle();
      expect(calls.single.arguments, {
        'path': 'attachment_fetch_tmp/first',
        'filename': 'notes.pdf',
        'mime': 'application/pdf',
      });
      for (final label in ['Save to Files', 'Share']) {
        await tester.tap(find.byTooltip('Attachment options'));
        await tester.pumpAndSettle();
        await tester.tap(find.text(label));
        await tester.pumpAndSettle();
      }
      expect(calls.map((call) => call.method), ['preview', 'save', 'share']);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
  );

  testWidgets(
    'download failure offers retry without opening a stale document',
    (tester) async {
      await start(tester);
      await tester.tap(find.text('notes.pdf'));
      files.first.completeError(Exception('offline'));
      await tester.pumpAndSettle();
      expect(calls, isEmpty);
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      expect(calls.single.method, 'preview');
      expect(files.requests.length, 2);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.iOS),
  );
  testWidgets('closing the card discards a late download', (tester) async {
    await start(tester);
    await tester.tap(find.text('notes.pdf'));
    await tester.pumpWidget(const SizedBox.shrink());
    files.first.complete('attachment_fetch_tmp/late');
    await tester.pumpAndSettle();
    expect(calls.single.method, 'discard');
    expect(calls.single.arguments, {'path': 'attachment_fetch_tmp/late'});
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  for (final failure in [false, true]) {
    testWidgets(
      'one compact strip and batch export, partial failure: $failure',
      (tester) async {
        await start(tester);
        files.failSecond = failure;
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: SizedBox(
                width: 340,
                child: AttachmentStrip(
                  accountId: 'source',
                  files: List.generate(
                    4,
                    (index) => AttachmentView(
                      id: 'file$index',
                      messageId: 'message',
                      filename: 'notes.pdf',
                      mimeType: 'application/pdf',
                    ),
                  ),
                ),
              ),
            ),
          ),
        );
        expect(
          tester.getSize(find.byType(AttachmentStrip)).height,
          lessThanOrEqualTo(54),
        );
        expect(find.text('Download all').hitTestable(), findsNothing);
        await tester.drag(
          find.byType(SingleChildScrollView),
          const Offset(-900, 0),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Download all'));
        await tester.tap(find.text('Download all'));
        await tester.tapAt(tester.getCenter(find.text('notes.pdf').last));
        expect(files.requests, hasLength(1));
        files.first.complete('attachment_fetch_tmp/first');
        await tester.pumpAndSettle();
        expect(
          files.requests,
          List.generate(
            failure ? 2 : 4,
            (index) => ('source', 'message', 'file$index'),
          ),
        );
        if (failure) {
          expect(calls.single.method, 'discard');
          expect(find.text('Retry'), findsOneWidget);
        } else {
          expect(calls.single.method, 'save');
          expect(calls.single.arguments, hasLength(4));
        }
      },
      variant: TargetPlatformVariant.only(TargetPlatform.iOS),
    );
  }
}
