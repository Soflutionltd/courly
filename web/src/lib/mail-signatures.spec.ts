// @vitest-environment jsdom
import { blake3 } from '@noble/hashes/blake3.js';
import { bytesToHex } from '@noble/hashes/utils.js';
import { describe, expect, it, vi, afterEach } from 'vitest';
import { answerMessage, sendMail } from './graph';
import { readSignatures, selectSignature, withHistory, composeHtml } from './mail-signatures';

const normal = {id:'a', body_html:'A', body_text:null, is_default:true, is_reply_default:false, sort_order:1};
const reply = {...normal, id:'b', body_html:'B', is_default:false, is_reply_default:true};
const mail = {subject:'Hi', text:'<example>\n&', to:[{address:'c@example.org'}],cc:[]};
const token = () => Promise.resolve('mock');
afterEach(() => {vi.unstubAllGlobals();});
describe('mailbox signatures and history', () => {
	it('reads the newest shared signature across folder pages', async () => {
		const packed = btoa(JSON.stringify({version:1, signatures:[normal, reply]}));
		const pages = [
			{value:[], '@odata.nextLink':'https://graph.microsoft.com/v1.0/me/mailFolders?$skip=250'},
			{value:[{id:'one',displayName:'Courly',isHidden:true}]},
			{value:[{subject:'signatures',lastModifiedDateTime:'2025',body:{content:'invalid'}},
				{subject:'signatures',lastModifiedDateTime:'2026',body:{content:packed}}]}
		];
		expect(await readSignatures(<T>() => Promise.resolve(pages.shift() as T))).toEqual([normal, reply]);
	});
	it('reuses the same draft after a failed patch', async () => {
		const attempt = {};
		const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(Response.json({value:[]}))
			.mockResolvedValueOnce(Response.json({id:'draft',body:{contentType:'html',content:'<body>original</body>'}}))
			.mockResolvedValueOnce(Response.json({}, {status:400}))
			.mockResolvedValueOnce(Response.json({value:[]}))
			.mockResolvedValueOnce(Response.json({})).mockResolvedValueOnce(new Response(null,{status:202}));
		vi.stubGlobal('fetch',fetchMock);
		await expect(answerMessage(token,'original','reply',mail,attempt)).rejects.toThrow();
		await answerMessage(token,'original','reply',mail,attempt);
		expect(fetchMock.mock.calls.filter(([url]) => typeof url === 'string' && url.endsWith('/createReply'))).toHaveLength(1);
	});
	it('keeps safe signature formatting without leaking private rules or actions', () => {
		const html = composeHtml('Hello', {...normal, body_html: '<!--courly-rule:private--><strong style="font-size:14px;position:fixed" onclick="bad()">Zoé</strong><script>bad()</script>'});
		expect(html).toContain('Zoé');
		expect(html).toContain('14px');
		expect(html).not.toMatch(/courly-rule|position|onclick|script|<hr/);
	});
	it.each([true, false])('limits private signatures to a single recipient (copy: %s)', async copied => {
		const hash = bytesToHex(blake3(new TextEncoder().encode(mail.to[0].address)));
		const personal = {...normal, id:'personal', is_default:false, body_html:`<!--courly-rule:${hash}--><b>Private</b>`};
		const content = btoa(JSON.stringify({version:1, signatures:[normal, personal]}));
		const fetchMock = vi.fn<typeof fetch>()
			.mockResolvedValueOnce(Response.json({value:[{id:'one',displayName:'Courly',isHidden:true}]}))
			.mockResolvedValueOnce(Response.json({value:[{subject:'signatures',body:{content}}]}))
			.mockResolvedValueOnce(new Response(null,{status:202}));
		vi.stubGlobal('fetch',fetchMock);
		await sendMail(token,{...mail,cc:copied ? [{address:'copy@example.org'}] : []});
		const body = fetchMock.mock.calls[2][1]?.body;
		if (typeof body !== 'string') throw new Error('Expected JSON message');
		const payload = JSON.parse(body) as { message: { body: { content: string } } };
		expect(payload.message.body.content.includes('Private')).toBe(!copied);
	});
	it('uses distinct defaults and falls back for replies', () => {
		expect(selectSignature([normal, reply], true)).toEqual(reply);
		expect(selectSignature([normal, reply], false)).toEqual(normal);
		expect(selectSignature([normal], true)).toEqual(normal);
		expect(selectSignature([reply], false)).toBeUndefined();
	});
	it('keeps new mail clear of dividers and escapes plain text', () => {
		expect(composeHtml(mail.text)).toBe('&lt;example&gt;<br>&amp;');
	});
	it('puts one divider before the previous message, preserving nested history', () => {
		const html = withHistory('signed', '<html><body><br><hr>old<hr>older</body></html>');
		expect(html).toMatch(/^<html><body>signed<hr [^>]+>old<hr>older/);
	});
	it('refuses to send with an unknown document version', async () => {
		const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(Response.json({value:[{id:'one',displayName:'Courly',isHidden:true}]}))
			.mockResolvedValueOnce(Response.json({value:[{subject:'signatures',body:{content:btoa('{"version":2}')}}]}));
		vi.stubGlobal('fetch',fetchMock);
		await expect(sendMail(token,mail)).rejects.toThrow('Unknown signature format');
		expect(fetchMock).toHaveBeenCalledTimes(2);
	});
	it.each(['reply','replyAll','forward'] as const)('preserves Exchange history for %s', async kind => {
		const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(Response.json({value:[]}))
			.mockResolvedValueOnce(Response.json({id:'draft',body:{contentType:'html',content:'<body>original</body>'}}))
			.mockResolvedValueOnce(Response.json({})).mockResolvedValueOnce(new Response(null,{status:202}));
		vi.stubGlobal('fetch',fetchMock);
		await answerMessage(token,'original',kind,mail);
		const payload = fetchMock.mock.calls[2][1]?.body;
		if (typeof payload !== 'string') throw new Error('Expected JSON message');
		const patch = JSON.parse(payload) as { body: { content: string } };
		expect(patch.body.content).toContain('&amp;<hr ');
		expect(fetchMock.mock.calls[3][0]).toMatch(/draft\/send$/);
	});
});
