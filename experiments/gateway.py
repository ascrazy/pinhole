"""What the comparisons share: requests through Cloudflare AI Gateway, their cost, and where the data is.

A variant of a model is written as model:detail:effort, such as luna:original:low. Both parts can be
left out from the right.
"""
import json, os, pathlib, threading, time, urllib.error, urllib.request

HOME = pathlib.Path.home()
# The folder has its old name on the computer where the photos were taken.
DATA = next((d for d in (HOME / "pinhole-m0", HOME / "osm-companion-m0") if d.exists()), HOME / "pinhole-m0")
FEE = 1.05  # Cloudflare's fee on credits
# name: (model, API, dollars per million input and output tokens)
MODELS = {
    "ember": ("meta/muse-ember-1.1", "chat", 0.07, 0.35),
    "haiku": ("anthropic/claude-haiku-5.5", "messages", 0.10, 0.50),
    "flash-lite": ("google/gemini-3.5-flash-lite", "chat", 0.30, 2.50),
    "flash": ("google/gemini-3.8-flash", "chat", 0.75, 3.75),
    "sonnet": ("anthropic/claude-sonnet-5.6", "messages", 2.00, 10.00),
    # In the form that "Sign in with ChatGPT" needs.
    "luna": ("openai/gpt-6-luna", "responses", 0.10, 0.50),
    "luna5": ("openai/gpt-5.6-luna", "responses", 0.20, 1.20),
    "terra": ("openai/gpt-6.1-terra", "responses", 1.00, 5.00),
    "sol": ("openai/gpt-6.2-sol", "responses", 2.00, 10.00),
    "astra": ("openai/gpt-6.3-astra", "responses", 8.00, 40.00),
    # These choose from a list and give chances.
    "jev": ("typesafe/jev-1.14.0", "run", 0.042, 0),
    "decisions": ("openai/decisions", "run", 0.10, 0),
    "gemini-decision": ("google/gemini-decision-2", "run", 0.10, 0),
}


def variant(text):
    """The model's name, image detail and reasoning effort."""
    name, detail, effort, *_ = text.split(":") + ["", ""]
    if name not in MODELS:
        raise SystemExit(f"unknown model {name}, choose from {', '.join(MODELS)}")
    return name, detail or "high", effort or "medium"


def price(name, tokens, usage):
    _, api, price_in, price_out = MODELS[name]
    counted = tokens[0]
    if api == "responses":
        # OpenAI charges a quarter more for what it writes to its cache, which it does by itself, and
        # at most a tenth for what it finds there.
        details = usage.get("input_tokens_details") or {}
        counted += 0.25 * details.get("cache_write_tokens", 0) - 0.9 * details.get("cached_tokens", 0)
    return (counted * price_in + tokens[1] * price_out) * FEE / 1e6


def first_time(name, result):
    """Dollars for this request if nothing had been in the cache, as for a new photo, and the credits it
    would use of a ChatGPT plan. OpenAI sells a credit for $0.04 and doesn't count writing to the cache:
    https://learn.chatgpt.com/docs/pricing, 2026-12-29."""
    tokens = result["input"], result["output"]
    _, api, price_in, price_out = MODELS[name]
    dollars = price(name, tokens, {"input_tokens_details": {"cache_write_tokens": tokens[0]}})
    return dollars, (tokens[0] * price_in + tokens[1] * price_out) / 1e6 / 0.04 if api == "responses" else None


def average(name, results):
    """The columns "$" and "credits" of a report."""
    both = [first_time(name, r) for r in results]
    if not both or name not in MODELS:
        return "-", "-"
    dollars = sum(d for d, _ in both) / len(both)
    return f"{dollars:.4f}", "-" if both[0][1] is None else f"{sum(c for _, c in both) / len(both):.3f}"


class Wallet:
    """Stops new requests at a limit, counting those under way. Writes down what was spent."""

    def __init__(self, limit, each):
        self.limit, self.each, self.spent, self.open, self.lock = limit, each, 0.0, 0, threading.Lock()

    def take(self):
        with self.lock:
            if self.spent + (self.open + 1) * self.each > self.limit:
                return False
            self.open += 1
            return True

    def settle(self, dollars, note):
        with self.lock:
            self.open -= 1
            self.spent += dollars
            self.each = max(self.each, dollars)
            with (DATA / "spending.log").open("a") as log:
                log.write(f"{time.strftime('%Y-%m-%d %H:%M:%S')} {dollars:.6f} {note}\n")


def post(path, body):
    """The answer and its seconds. An error is an answer with "error"."""
    request = urllib.request.Request(
        f"https://api.cloudflare.com/client/v4/accounts/{os.environ['CLOUDFLARE_ACCOUNT_ID']}/ai/{path}",
        json.dumps(body).encode(),
        {"Authorization": "Bearer " + os.environ["CLOUDFLARE_AI_GATEWAY_TOKEN"], "Content-Type": "application/json",
         "User-Agent": "pinhole/0.1", "cf-aig-gateway-id": os.environ["CLOUDFLARE_GATEWAY_ID"],
         "cf-aig-collect-log-payload": "false", "cf-aig-skip-cache": "true"})
    started = time.monotonic()
    try:
        with urllib.request.urlopen(request, timeout=300) as response:
            reply = last_event(response) if body.get("stream") else json.load(response)
    except urllib.error.HTTPError as error:
        reply = {"error": f"HTTP {error.code}: {error.read().decode(errors='replace')[:600]}"}
    except (OSError, ValueError) as error:
        reply = {"error": f"{type(error).__name__}: {error}"}
    return reply, time.monotonic() - started


def last_event(lines):
    """The whole response, which is in the last event of the stream."""
    for line in lines:
        if line.startswith(b"data: {"):
            event = json.loads(line[6:])
            if event.get("type") == "response.completed":
                return event["response"]
            if event.get("type") in ("response.failed", "response.incomplete", "error"):
                return {"error": json.dumps(event)[:600], "usage": (event.get("response") or {}).get("usage")}
    return {"error": "the stream ended early"}


def ask(name, system, text, schema, effort, jpeg=None, detail="high"):
    """Asks for JSON in a strict format. Returns a dict with "answer" or "error"."""
    import base64
    model, api, *_ = MODELS[name]
    image = jpeg and base64.b64encode(jpeg).decode()
    url = f"data:image/jpeg;base64,{image}"
    if api == "messages":
        path = "v1/messages"
        parts = [{"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": image}}] if jpeg else []
        body = {"model": model, "max_tokens": 8000, "system": system,
                "output_config": {"effort": effort, "format": {"type": "json_schema", "schema": schema}},
                "messages": [{"role": "user", "content": [*parts, {"type": "text", "text": text}]}]}
    elif api == "chat":
        path = "v1/chat/completions"
        parts = [{"type": "image_url", "image_url": {"url": url, "detail": detail}}] if jpeg else []
        body = {"model": model, "max_completion_tokens": 8000, "reasoning_effort": effort,
                "response_format": {"type": "json_schema", "json_schema": {"name": "answer", "strict": True, "schema": schema}},
                "messages": [{"role": "system", "content": system},
                             {"role": "user", "content": [*parts, {"type": "text", "text": text}]}]}
    else:
        path = "v1/responses"
        parts = [{"type": "input_image", "image_url": url, "detail": detail}] if jpeg else []
        # A ChatGPT plan needs store and stream like this, refuses system messages, and has no
        # max_output_tokens. That is only here to limit the cost.
        body = {"model": model, "instructions": system, "store": False, "stream": True, "max_output_tokens": 12000,
                "reasoning": {"effort": effort},
                "text": {"format": {"type": "json_schema", "name": "answer", "strict": True, "schema": schema}},
                "input": [{"role": "user", "content": [*parts, {"type": "input_text", "text": text}]}]}
    reply, seconds = post(path, body)
    usage = reply.get("usage") or {}
    result = {"seconds": round(seconds, 1), "usage": usage}
    if reply.get("error"):
        result["error"], content = str(reply["error"]), ""
    elif api == "messages":
        content = "".join(part.get("text", "") for part in reply["content"])
    elif api == "chat":
        content = reply["choices"][0]["message"].get("content") or ""
    else:
        content = "".join(part.get("text", "") for item in reply["output"] if item["type"] == "message" for part in item["content"])
    tokens = usage.get("input_tokens", usage.get("prompt_tokens", 0)), usage.get("output_tokens", usage.get("completion_tokens", 0))
    if api == "chat":  # Gemini counts its reasoning outside completion_tokens; the total has everything.
        tokens = tokens[0], max(tokens[1], usage.get("total_tokens", 0) - tokens[0])
    result |= {"input": tokens[0], "output": tokens[1], "dollars": price(name, tokens, usage)}
    if "error" not in result:
        try:
            result["answer"] = json.loads(content)
        except ValueError:
            result["error"] = "not JSON: " + content[:500]
    return result
