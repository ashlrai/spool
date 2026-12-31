"""Offline responses to three guild slash commands. This module has no transport."""
import re
import unicodedata


COMMANDS = [
    dict(type=1, name="start", description="Try Spool locally without an account"),
    dict(type=1, name="docs", description="Find public Spool guides and examples"),
    dict(type=1, name="ask", description="Ask about the public Spool guides", options=[
        dict(type=3, name="question", required=True, min_length=1, max_length=240,
             description="A general question. Leave out secrets, logs and private details.")]),
]

REPO = "https://github.com/ashlrai/spool"
PAGES = REPO + "/blob/f4d5eede5f497572da14dd2ab45290aced53dcd3/"
GUIDES = PAGES + "docs/"
START = (
    "Check the prerequisites and install for your system in step 1. Use a fresh demo "
    "folder name in both lines of step 2. “This needs no account and stays on your computer.”\n"
    f"<{GUIDES}start.md?plain=1#L6-L58>\nTry /docs or /ask next. Keep private details out of chat."
)
DOCS = (
    "Use `spool docs` locally. “The program has the same pages, for its own "
    "version and without a network.”\n"
    f"Index <{GUIDES}README.md>\nFirst run <{GUIDES}start.md>\n"
    f"Checks <{GUIDES}checks.md>\nContribute a case <{PAGES}examples/community/README.md>\n"
    "Try /ask with “What is a job?” or “How do I report a bug?”"
)
SECURITY = (
    "Keep vulnerabilities and sensitive details out of chat and public issues. "
    f"Check the repository's Security tab for reporting options. <{REPO}/security>"
)
REPORT = (
    f"Search existing issues first. <{REPO}/issues>\n"
    "Describe a non-sensitive bug in your own words in the blank form. Give expected "
    "and observed behavior, Spool version or commit, operating system, CLI or desktop, "
    "a minimal synthetic reproduction, redacted evidence and what would prove a fix. "
    "Omit credentials, private prompts, local paths, account and customer data.\n"
    f"<{REPO}/issues/new?template=report.md>\n{SECURITY}"
)
LIMIT = (
    "I cover public documentation only. I can't handle secrets, inspect or control a "
    "factory, run commands or message anyone. Keep private details out of chat."
)


def answer(question):
    """Match the whole question. Never put any of it into an answer or a URL."""
    words = " ".join(unicodedata.normalize("NFKC", question).casefold().split()).strip(" ?!.")
    if re.search(r"\b(security|vulnerabilit(?:y|ies)|exploit)\b", words):
        return SECURITY
    if re.match(r"(?:run|pause|stop|resume|retry|cancel|send|execute)\b", words):
        return LIMIT
    topic = re.sub(r"^(?:(?:how|where) (?:can|do) i |can i |how to )", "", words)
    if re.fullmatch(r"(?:file|report|submit|i found) (?:(?:a|an|this) )?"
                    r"(?:bug|problem|issue|crash)|bug report", topic):
        return REPORT
    if re.fullmatch(r"get started(?: with spool)?|start with spool|(?:try|run) (?:spool|it|the demo)"
                    r"(?: offline| without (?:an account|signing in))?|(?:is there an )?offline demo"
                    r"|do i need an account (?:to try spool|for the demo)", topic):
        return START
    if re.fullmatch(r"(?:install|download)(?: spool)?(?: on (?:macos|linux|windows))?"
                    r"|what do i need to install spool", topic):
        return ("“You need Git and Python 3.9 or newer.” See your system's extra requirements "
                f"and installer in step 1. <{GUIDES}start.md?plain=1#L6-L32>")
    if topic in ("what is spool", "what does spool do", "what is a software factory",
                 "what is a factory"):
        return ("Spool coordinates agents, computers and checks. “A software factory is a "
                "repeatable way to turn engineering goals into checked, useful software.” "
                f"<{GUIDES}software-factory.md?plain=1#L1-L27>")
    if re.fullmatch(r"(?:use )?claude(?: code)? and codex(?: together)?", topic):
        return ("“Claude Code and Codex can work on the same project with their separate "
                "sign-ins.” Give each independent job its own check. "
                f"<{GUIDES}claude-code-and-codex.md?plain=1#L1-L29>")
    if topic in ("use a local model", "use local models", "use ollama", "does spool support ollama"):
        return ("Spool supports local models. Check the local server's settings before use. "
                "“That server can still pass requests on, so switch its cloud features off.” "
                f"<{GUIDES}providers.md?plain=1#L396-L403>")
    if topic in ("what is spool check", "how does spool check work", "run checks"):
        return ("`spool check` “runs the checks that a change can affect, side by side” "
                f"and needs Git and one file. <{GUIDES}checks.md?plain=1#L1-L6>")
    if topic in ("what is a job", "what is a spool job", "how do jobs work"):
        return ("Give the job a goal and a check. Spool keeps the result as a patch and "
                f"“your files stay as they are until you take a patch.” <{GUIDES}queue.md?plain=1#L1-L5>")
    if topic in ("where are the docs", "find the docs", "docs", "documentation"):
        return DOCS
    if topic in ("contribute", "contribute to spool", "help out", "contribute a case"):
        return ("Try a scheduling challenge. “You can work offline with just the `spool` "
                f"executable.” <{PAGES}examples/community/README.md?plain=1#L1-L24>")
    if topic in ("what is the latest version", "what's the latest version", "latest release",
                 "what is the latest spool version", "where are the releases"):
        return ("I can't verify the latest version offline. Check the published downloads "
                f"<{REPO}/releases> and the file guide <{GUIDES}releases.md?plain=1#L51-L64>.")
    if re.search(r"\b(?:secret|token|key|password|private|factory|pairing|usage|status|"
                 r"queue|inbox|job|remote|chat|shell|member|dm|command|send|pause|run|vault|"
                 r"resume|ignore|credential)s?\b", words):
        return LIMIT
    return "I can't verify that from the reviewed guides. Try /docs or ask a maintainer. " + LIMIT


def reply(event, *, application_id, guild_id, channel_id):
    """Take only the reduced fields of an already verified interaction. None means ignore."""
    scope = dict(application_id=application_id, guild_id=guild_id, channel_id=channel_id)
    if not all(isinstance(v, str) and re.fullmatch(r"[1-9][0-9]{0,19}", v) for v in scope.values()):
        return None
    expected = dict(scope, type=2, context=0, authorizing_integration_owners={"0": guild_id})
    if (not isinstance(event, dict) or set(event) != set(expected) | {"data"}
            or type(event["type"]) is not int or type(event["context"]) is not int
            or any(event[k] != v for k, v in expected.items())):
        return None
    data = event["data"]
    if (not isinstance(data, dict) or set(data) - {"name", "type", "guild_id", "options"}
            or data.get("guild_id") != guild_id or type(data.get("type")) is not int
            or data["type"] != 1):
        return None
    name, options = data.get("name"), data.get("options", [])
    if name in ("start", "docs") and options == []:
        content = START if name == "start" else DOCS
    elif name == "ask" and isinstance(options, list) and len(options) == 1:
        option = options[0]
        if (not isinstance(option, dict) or set(option) != {"name", "type", "value"}
                or option["name"] != "question" or type(option["type"]) is not int
                or option["type"] != 3):
            return None
        question = option["value"]
        if not isinstance(question, str) or len(question) > 240 or not question.strip():
            return None
        content = answer(question)
    else:
        return None
    # Ephemeral, no link previews and no mentions.
    return {"type": 4, "data": {"content": content, "flags": 64 | 4,
                                "allowed_mentions": {"parse": []}}}


if __name__ == "__main__":
    room = dict(application_id="1", guild_id="2", channel_id="3")
    for spec in COMMANDS:
        fields = dict(type=1, name=spec["name"], guild_id="2")
        if spec["name"] == "ask":
            fields["options"] = [dict(type=3, name="question", value="How do I report a bug?")]
        sample = dict(room, type=2, context=0, authorizing_integration_owners={"0": "2"}, data=fields)
        print("/" + spec["name"], reply(sample, **room)["data"]["content"], sep="\n", end="\n\n")
