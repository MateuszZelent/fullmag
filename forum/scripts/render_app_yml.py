#!/usr/bin/env python3
"""Render a hardened Discourse containers/app.yml from a validated operator .env file."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import stat


FORUM_DIR = Path(__file__).resolve().parents[1]
CONFIG_DIR = FORUM_DIR / "config"
TEMPLATES = {
    "standalone": CONFIG_DIR / "app.standalone.yml.tmpl",
    "reverse-proxy": CONFIG_DIR / "app.reverse-proxy.yml.tmpl",
}

REQUIRED_KEYS = (
    "DISCOURSE_HOSTNAME",
    "DISCOURSE_DEVELOPER_EMAILS",
    "DISCOURSE_SMTP_ADDRESS",
    "DISCOURSE_SMTP_PORT",
    "DISCOURSE_SMTP_USER_NAME",
    "DISCOURSE_SMTP_PASSWORD",
    "DISCOURSE_SMTP_ENABLE_START_TLS",
    "DISCOURSE_SMTP_DOMAIN",
    "DISCOURSE_NOTIFICATION_EMAIL",
    "DISCOURSE_DB_SHARED_BUFFERS",
    "DISCOURSE_UNICORN_WORKERS",
    "FULLMAG_FORUM_HOST_DIR",
)

RAW_SECRET_KEYS = frozenset({"DISCOURSE_SMTP_PASSWORD"})

PLACEHOLDER_SUBSTRINGS = (
    "change-me",
    "changeme",
    "replace-me",
    "example.org",
    "example.com",
    "example.net",
)

EXACT_PLACEHOLDERS = frozenset({"todo", "app-change-me"})

HOSTNAME_RE = re.compile(
    r"^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)+$"
)
EMAIL_RE = re.compile(r"^[^@\s]+@[^@\s]+\.[^@\s]+$")
SHARED_BUFFERS_RE = re.compile(r"^[1-9][0-9]*(?:MB|GB)$")
TOKEN_RE = re.compile(r"__([A-Z0-9_]+)__")


def parse_env_file(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for lineno, raw_line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if "=" not in raw_line:
            raise ValueError(f"{path}:{lineno}: expected KEY=VALUE syntax")
        raw_key, raw_value = raw_line.split("=", 1)
        key = raw_key.strip()
        if not re.fullmatch(r"[A-Z][A-Z0-9_]*", key):
            raise ValueError(f"{path}:{lineno}: invalid variable name {key!r}")
        if key in RAW_SECRET_KEYS:
            value = raw_value.rstrip("\r\n")
            if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
                value = value[1:-1]
        else:
            value = raw_value.strip()
            if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
                value = value[1:-1]
        values[key] = value
    return values


def _yaml_double_quote_escape(value: str) -> str:
    for ch in value:
        code = ord(ch)
        if code < 0x20 or code == 0x7F or ch in ("\x85", "\u2028", "\u2029"):
            raise ValueError("Environment values must not contain control characters or line separators")
    return value.replace("\\", "\\\\").replace('"', '\\"')


def _is_placeholder(value: str) -> bool:
    lowered = value.strip().lower()
    if lowered in EXACT_PLACEHOLDERS:
        return True
    return any(marker in lowered for marker in PLACEHOLDER_SUBSTRINGS)


def validate_config(env: dict[str, str]) -> None:
    missing = [key for key in REQUIRED_KEYS if not env.get(key, "").strip()]
    if missing:
        raise ValueError(f"Missing required configuration keys: {', '.join(missing)}")

    for key in REQUIRED_KEYS:
        val = env[key]
        if _is_placeholder(val):
            raise ValueError(f"{key} still contains a placeholder value")

    for host_key in ("DISCOURSE_HOSTNAME", "DISCOURSE_SMTP_ADDRESS", "DISCOURSE_SMTP_DOMAIN"):
        if not HOSTNAME_RE.fullmatch(env[host_key].strip().lower()):
            raise ValueError(f"Invalid {host_key}: {env[host_key]!r}")

    emails = [item.strip() for item in env["DISCOURSE_DEVELOPER_EMAILS"].split(",") if item.strip()]
    if not emails or not all(EMAIL_RE.fullmatch(item) for item in emails):
        raise ValueError(f"Invalid DISCOURSE_DEVELOPER_EMAILS: {env['DISCOURSE_DEVELOPER_EMAILS']!r}")

    if not EMAIL_RE.fullmatch(env["DISCOURSE_NOTIFICATION_EMAIL"].strip()):
        raise ValueError(f"Invalid DISCOURSE_NOTIFICATION_EMAIL: {env['DISCOURSE_NOTIFICATION_EMAIL']!r}")

    try:
        port = int(env["DISCOURSE_SMTP_PORT"].strip())
    except ValueError as exc:
        raise ValueError(f"Invalid DISCOURSE_SMTP_PORT: {env['DISCOURSE_SMTP_PORT']!r}") from exc
    if not (1 <= port <= 65535):
        raise ValueError(f"DISCOURSE_SMTP_PORT out of range: {port}")

    if env["DISCOURSE_SMTP_ENABLE_START_TLS"].strip().lower() not in ("true", "false"):
        raise ValueError("DISCOURSE_SMTP_ENABLE_START_TLS must be 'true' or 'false'")

    if not SHARED_BUFFERS_RE.fullmatch(env["DISCOURSE_DB_SHARED_BUFFERS"].strip()):
        raise ValueError(
            f"DISCOURSE_DB_SHARED_BUFFERS must look like '256MB' or '1GB': {env['DISCOURSE_DB_SHARED_BUFFERS']!r}"
        )

    try:
        workers = int(env["DISCOURSE_UNICORN_WORKERS"].strip())
    except ValueError as exc:
        raise ValueError(f"Invalid DISCOURSE_UNICORN_WORKERS: {env['DISCOURSE_UNICORN_WORKERS']!r}") from exc
    if not (1 <= workers <= 32):
        raise ValueError(f"DISCOURSE_UNICORN_WORKERS out of safe range (1..32): {workers}")

    host_dir = env["FULLMAG_FORUM_HOST_DIR"].strip()
    if (
        not host_dir.startswith("/")
        or host_dir == "/"
        or ".." in Path(host_dir).parts
    ):
        raise ValueError(f"FULLMAG_FORUM_HOST_DIR must be a non-root absolute POSIX path: {host_dir!r}")


def render_app_yml(env: dict[str, str], *, mode: str = "standalone") -> str:
    if mode not in TEMPLATES:
        raise ValueError(f"Unsupported mode {mode!r}; expected one of {sorted(TEMPLATES)}")
    validate_config(env)

    template = TEMPLATES[mode].read_text(encoding="utf-8")
    values: dict[str, str] = {}
    for key in REQUIRED_KEYS:
        raw = env[key] if key in RAW_SECRET_KEYS else env[key].strip()
        if key == "DISCOURSE_SMTP_ENABLE_START_TLS":
            raw = raw.lower()
        values[key] = _yaml_double_quote_escape(raw)

    unknown_tokens: set[str] = set()

    def _substitute(match: re.Match[str]) -> str:
        token_name = match.group(1)
        if token_name not in values:
            unknown_tokens.add(match.group(0))
            return match.group(0)
        return values[token_name]

    rendered = TOKEN_RE.sub(_substitute, template)
    if unknown_tokens:
        raise ValueError(f"Unresolved template tokens remained: {sorted(unknown_tokens)}")
    return rendered


def write_restricted(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = path.with_name(f".{path.name}.tmp.{os.getpid()}")
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    fd = os.open(tmp_path, flags, stat.S_IRUSR | stat.S_IWUSR)
    try:
        os.fchmod(fd, stat.S_IRUSR | stat.S_IWUSR)
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(content)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(tmp_path, path)
    except Exception:
        try:
            tmp_path.unlink(missing_ok=True)
        except OSError:
            pass
        raise


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--env-file", type=Path, required=True, help="Path to operator .env file")
    parser.add_argument(
        "--mode",
        choices=sorted(TEMPLATES),
        default="standalone",
        help="Container networking/TLS layout",
    )
    parser.add_argument("--output", type=Path, required=True, help="Destination containers/app.yml path")
    args = parser.parse_args(argv)

    env = parse_env_file(args.env_file)
    rendered = render_app_yml(env, mode=args.mode)
    write_restricted(args.output, rendered)
    print(f"Wrote hardened Discourse config ({args.mode}) to {args.output} with mode 0600.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
