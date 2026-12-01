// The landing page is static files (public/). This only runs for Party links,
// /party/<code>, which all show public/party.html, and friend links,
// /u/<username>, which show public/user.html; each page reads the code or
// name from the address. Phones with Tonearm open these links in the app
// instead (public/.well-known/assetlinks.json).
export default {
  async fetch(req: Request, env: { ASSETS: { fetch(req: Request): Promise<Response> } }): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname.startsWith("/party/")) {
      return env.ASSETS.fetch(new Request(new URL("/party", url), req));
    }
    if (url.pathname.startsWith("/u/")) {
      return env.ASSETS.fetch(new Request(new URL("/user", url), req));
    }
    return env.ASSETS.fetch(req);
  },
};
