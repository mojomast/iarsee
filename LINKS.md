# Links and image previews

In the main conversation timeline, select **Review link** below a message to see its destination. Use `/links` to find recent links in the active conversation. The message remains selectable, and opening the review does not contact the site.

- **Copy link** puts the full reviewed URL on the clipboard without contacting the site.
- **Open in browser** checks that the HTTPS destination resolves only to public addresses, then hands the URL to your default browser. Your browser handles its own DNS, proxies, redirects, cookies, and subsequent requests.
- **Load image** requests that URL once and shows the image below matching messages in the same conversation. It does not open the browser. The site can see your IP address and the URL path and query, including any tracking or access token in the link. The fragment is not sent.

iarsee does not request previews on message arrival, during scrolling, or while reviewing or copying a link. The preview request uses verified TLS on port 443, connects only to checked public addresses, sends no cookies, credentials, or referrer, and does not use a proxy, follow redirects, load local files, or fetch resources referenced by the response.

Previews accept PNG, JPEG, GIF and WebP served as images. Animated images are shown as stills. Downloads are limited to 4 MiB and requests to 10 seconds. Sources may be up to 2,048 pixels on either edge and are displayed at up to 320 × 180 pixels. iarsee holds at most 16 previews in memory, with no on-disk preview cache. Choose **Clear previews** to remove them and cancel a pending request.

The timeline offers up to four distinct HTTPS links per message. `/links` lists up to ten from the most recent 300 lines, newest message first.
