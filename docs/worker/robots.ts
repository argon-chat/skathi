export default {
  async fetch(request: Request): Promise<Response> {
    if (request.method !== "GET" && request.method !== "HEAD") {
      return new Response(null, { status: 405, headers: { Allow: "GET, HEAD" } });
    }
    const source = await fetch("https://skathi.land/robots.txt", { redirect: "manual" });
    if (!source.ok || !source.headers.get("content-type")?.startsWith("text/plain")) {
      return new Response(null, { status: 503 });
    }
    const body = (await source.text()).replace(
      /(^|\r?\n\r?\n)(User-agent:[ \t]*(?:Baiduspider|PetalBot)[ \t]*\r?\n)Disallow:[ \t]*\/[ \t]*(?=\r?\n\r?\n|\r?\n?$)/gi,
      "$1$2Allow: /",
    );
    return new Response(request.method === "HEAD" ? null : body, {
      headers: {
        "Content-Type": "text/plain; charset=utf-8",
        "Cache-Control": "public, max-age=300",
        "X-Content-Type-Options": "nosniff",
      },
    });
  },
};
