import 'package:courly_mobile/widgets/search_highlight.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets(
    'keeps the excerpt and marks only longest Unicode word prefixes',
    (tester) async {
      const excerpt = '…Jonathan 😃 Réunion_nathalie 𐐀bc 日本語 9nath';
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: SearchHighlight(
            excerpt,
            terms: searchTerms('ré "RÉUN" NATH 𐐨b 日本 a'),
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
          ),
        ),
      );
      final text = tester.widget<Text>(find.text(excerpt));
      expect(text.maxLines, 2);
      final spans = (text.textSpan! as TextSpan).children!
          .whereType<TextSpan>();
      expect(
        spans
            .where(
              (span) => span.style?.backgroundColor == const Color(0xffffe04d),
            )
            .map((span) => span.text),
        ['Réun', 'nath', '𐐀b', '日本'],
      );
    },
  );

  test('keeps people and skips filters and single code points', () {
    expect(searchTerms('from:"John Doe" is:read with:Jo 𐐀 a'), [
      'John Doe',
      'Jo',
    ]);
  });

  test('never embeds query source in mail JavaScript', () {
    final script = highlightMailScript(searchTerms('");alert(1);// </script>'));
    expect(script, isNot(contains('alert')));
    expect(script, isNot(contains('</script>')));
    expect(script, isNot(contains('innerHTML')));
  });
}
