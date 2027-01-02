"""Private, per-turn Markdown output. Never expose a report to the review workspace."""
import os
import re
import tempfile
import time


RECEIPT = re.compile(r"^[ \t]*AGY_READ[ \t]+([a-f0-9]{8})[ \t]+([a-f0-9]{8})[ \t]*\r?$", re.M)


class TurnReport:
    def __init__(self, path, state, command, step=None):
        self.path = path
        self.turn = state["turns"] + 1
        self.title = (f"# Antigravity — {state['topic']}, tura {self.turn}\n\n"
                      f"- Operacja „{command}”" + (f", krok {step}" if step else "") + "\n"
                      f"- Model {state['model']}\n")
        self.parts = []
        self.next_snapshot = 0
        # Refuse even a dangling symlink or a file left by an interrupted send.
        with path.open("x", encoding="utf-8") as f:
            f.write(self.title + "- Stan unconfirmed\n")
            f.flush()
            os.fsync(f.fileno())

    def progress(self, review, step):
        # Only the public response stream. No system, reasoning, user, tool or diagnostic events.
        delta = step.get("text_delta")
        if not isinstance(delta, str) or not delta:
            return
        self.parts.append(delta)
        now = time.monotonic()
        if now >= self.next_snapshot or step.get("state") == "DONE":
            self.write(review)
            self.next_snapshot = now + 1

    def write(self, review, *, answer=None, error=None):
        confirmed = answer is not None
        status = "ready" if confirmed else "unconfirmed"
        lines = [self.title, f"- Stan {status}\n"]
        if review.init_id:
            lines.append(f"- Rozmowa {review.init_id}\n")
        if error:
            lines.append(f"- Kod błędu {error}\n")
        coverage = review.coverage()
        for name in sorted(set(review.state.get("required_files", [])) | set(coverage)):
            evidence = ", ".join(sorted(review.evidence.get(name, [])))
            lines.append(f"- {name} — {coverage.get(name, 'unread')}" + (f" ({evidence})" if evidence else "") + "\n")
        if confirmed:
            lines.append("\n## Odpowiedź do niezależnego sprawdzenia\n\n")
        else:
            lines.append("\n## Zapis niepotwierdzony\n\n"
                         "Może być niepełny. Nie stanowi przyjętej recenzji ani zgody na działanie.\n\n")
            result = review.result or {}
            answer = ""
            if error in (None, "incomplete_reads", "response_too_long", "timeout",
                         "empty_response", "no_result", "interrupted", "cli_exit"):
                if not result:
                    answer = "".join(self.parts)
                elif (review.init_id and result.get("conversation_id") == review.init_id
                      and result.get("status") in ("SUCCESS", "TIMEOUT") and not result.get("denied_actions")):
                    response = result.get("response")
                    answer = response if isinstance(response, str) and response.strip() else "".join(self.parts)
                if review.markers:
                    answer = RECEIPT.sub("", answer).strip()
        # Render untrusted Markdown as literal text, including nested fences, images and HTML.
        if answer:
            body = answer.replace("\r\n", "\n").replace("\r", "\n")
            lines.append("    " + body.replace("\n", "\n    ") + "\n")
        else:
            lines.append("Brak dostępnej treści odpowiedzi.\n")
        # Replace the last durable snapshot without partially overwriting it.
        with tempfile.NamedTemporaryFile(dir=self.path.parent, mode="w", encoding="utf-8",
                                         delete=False) as f:
            try:
                f.writelines(lines)
                f.flush()
                os.fsync(f.fileno())
                os.replace(f.name, self.path)
            finally:
                if os.path.exists(f.name):
                    os.unlink(f.name)
