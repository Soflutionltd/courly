const subscriptions = 'https://graph.microsoft.com/v1.0/subscriptions';
const callback = 'https://relay.soflution.com/courly-notify/events';
const resource = "me/mailFolders('inbox')/messages";
const day = 86400000;

export function graphRenewal(now, request = fetch) {
  return async function renew(entry) {
    const { account } = entry;
    const options = () => ({ redirect: 'error', signal: AbortSignal.timeout(15000) });
    const authorization = await request('https://login.microsoftonline.com/common/oauth2/v2.0/token', {
      ...options(), method: 'POST', body: new URLSearchParams({
        grant_type: 'refresh_token', client_id: account.client,
        refresh_token: entry.refresh || account.refresh, scope: account.scope
      })
    });
    if (!authorization.ok) throw new Error('Authorization refused');
    const grant = await authorization.json();
    if (!grant.access_token) throw new Error('Missing authorization');
    const graph = (url, method = 'GET', body) => request(url, {
      ...options(), method, body: JSON.stringify(body),
      headers: { authorization: 'Bearer ' + grant.access_token, 'content-type': 'application/json' }
    });
    const expirationDateTime = new Date(now() + 6 * day).toISOString();
    const confirmed = subscription => {
      if (!/^[a-zA-Z0-9-]{1,128}$/.test(subscription.id ?? '')) throw new Error('Invalid subscription');
      return { subscription: subscription.id, next: now() + day,
        refresh: grant.refresh_token || entry.refresh || account.refresh };
    };
    async function extend(id) {
      if (!/^[a-zA-Z0-9-]{1,128}$/.test(id)) throw new Error('Invalid subscription');
      const response = await graph(subscriptions + '/' + id, 'PATCH', { expirationDateTime });
      if (response.status === 404) return null;
      if (!response.ok) throw new Error('Renewal failed');
      return confirmed(await response.json());
    }
    if (entry.subscription) {
      const updated = await extend(entry.subscription);
      if (updated) return updated;
    }
    // Adopt the existing phone-created subscription only after verifying ownership.
    let url = subscriptions;
    const visited = new Set();
    while (url) {
      if (url.split('?')[0] !== subscriptions || visited.has(url) || visited.size >= 50)
        throw new Error('Invalid pagination');
      visited.add(url);
      const page = await graph(url);
      if (!page.ok) throw new Error('Listing failed');
      const listing = await page.json();
      for (const row of listing.value) {
        if (row.notificationUrl !== callback || row.changeType !== 'created' ||
            !/^[a-zA-Z0-9-]{1,128}$/.test(row.id)) continue;
        const detail = await graph(subscriptions + '/' + row.id);
        if (!detail.ok) continue;
        const info = await detail.json();
        if (info.clientState !== account.state || info.notificationUrl !== callback ||
            info.resource?.replace(/^\//, '').toLowerCase() !== resource.toLowerCase()) continue;
        const updated = await extend(row.id);
        if (updated) return updated;
      }
      url = listing['@odata.nextLink'];
    }
    const created = await graph(subscriptions, 'POST', {
      notificationUrl: callback, changeType: 'created', resource, expirationDateTime,
      clientState: account.state
    });
    if (created.status !== 201) throw new Error('Subscription failed');
    return confirmed(await created.json());
  };
}
