#!/usr/bin/env python3
"""Render a hardened Discourse containers/app.yml from a validated operator .env file."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import stat
import sys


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

FORBIDDEN_PLACEHOLDERS = {
    "change-me",
    "changeme",
    "replace-me",
    "todo",
    "app-change-me",
    "smtp-relay.example.org",
    "example.com",
    "example.org",
}

HOSTNAME_RE = re.compile(r"^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)+$")
EMAIL_RE = re.compile(r"^[^@\s]+@[^@\s]+\.[^@\s]+$")
SHARED_BUFFERS_RE = re.compile(r"^[1-9][0-9]*(?:MB|GB)$")


def parse_env_file(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for lineno, raw_line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if "=" not in line:
            raise ValueError(f"{path}:{lineno}: expected KEY=VALUE syntax")
        key, value = line.split("=", 1)
        key = key.strip()
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
            value = value[1:-1]
        if not re.fullmatch(r"[A-Z][A-Z0-9_]*", key):
            raise ValueError(f"{path}:{lineno}: invalid variable name {key!r}")
        values[key] = value
    return values


def _yaml_double_quote_escape(value: str) -> str:
    if "\n" in value or "\r" in value:
        raise ValueError("Environment values must be single-line strings")
    return value.replace("\\", "\\\\").replace('"', '\\"')


def validate_config(env: dict[str, str]) -> None:
    missing = [key for key in REQUIRED_KEYS if not env.get(key, "").strip()]
    if missing:
        raise ValueError(f"Missing required configuration keys: {', '.join(missing)}")

    for key in REQUIRED_KEYS:
        val = env[key].strip()
        if val.lower() in FORBIDDEN_PLACEHOLDERS or "example.org" in val.lower() or "example.com" in val.lower():
            raise ValueError(f"{key} still contains a placeholder value: {val!r}")

    if not HOSTNAME_RE.fullmatch(env["DISCOURSE_HOSTNAME"].lower()):
        raise ValueError(f"Invalid DISCOURSE_HOSTNAME: {env['DISCOURSE_HOSTNAME']!r}")

    emails = [item.strip() for item in env["DISCOURSE_DEVELOPER_EMAILS"].split(",") if item.strip()]
    if not emails or not all(EMAIL_RE.fullmatch(item) for item in emails):
        raise ValueError(f"Invalid DISCOURSE_DEVELOPER_EMAILS: {env['DISCOURSE_DEVELOPER_EMAILS']!r}")

    if not EMAIL_RE.fullmatch(env["DISCOURSE_NOTIFICATION_EMAIL"]):
        raise ValueError(f"Invalid DISCOURSE_NOTIFICATION_EMAIL: {env['DISCOURSE_NOTIFICATION_EMAIL']!r}")

    try:
        port = int(env["DISCOURSE_SMTP_PORT"])
    except ValueError as exc:
        raise ValueError(f"Invalid DISCOURSE_SMTP_PORT: {env['DISCOURSE_SMTP_PORT']!r}") from exc
    if not (1 <= port <= 65535):
        raise ValueError(f"DISCOURSE_SMTP_PORT out of range: {port}")

    if env["DISCOURSE_SMTP_ENABLE_START_TLS"].lower() not in ("true", "false"):
        raise ValueError("DISCOURSE_SMTP_ENABLE_START_TLS must be 'true' or 'false'")

    if not SHARED_BUFFERS_RE.fullmatch(env["DISCOURSE_DB_SHARED_BUFFERS"]):
        raise ValueError(
            f"DISCOURSE_DB_SHARED_BUFFERS must look like '256MB' or '1GB': {env['DISCOURSE_DB_SHARED_BUFFERS']!r}"
        )

    try:
        workers = int(env["DISCOURSE_UNICORN_WORKERS"])
    except ValueError as exc:
        raise ValueError(f"Invalid DISCOURSE_UNICORN_WORKERS: {env['DISCOURSE_UNICORN_WORKERS']!r}") from exc
    if not (1 <= workers <= 32):
        raise ValueError(f"DISCOURSE_UNICORN_WORKERS out of safe range (1..32): {workers}")

    host_dir = env["FULLMAG_FORUM_HOST_DIR"]
    if not host_dir.startswith("/") or ".." in Path(host_dir).parts:
        raise ValueError(f"FULLMAG_FORUM_HOST_DIR must be a clean absolute POSIX path: {host_dir!r}")


def render_app_yml(
    env: dict[str, str],
    *,
    mode: str = "standalone",
    enable_ai_plugin: bool = False,
) -> str:
    if mode not in TEMPLATES:
        raise ValueError(f"Unsupported mode {mode!r}; expected one of {sorted(TEMPLATES)}")
    validate_config(env)

    template = TEMPLATES[mode].read_text(encoding="utf-8")
    optional_lines = (
        ["          - git clone https://github.com/discourse/discourse-ai.git"]
        if enable_ai_plugin
        else []
    )
    optional_block = "\n".join(optional_lines)
    rendered = template.replace("__OPTIONAL_PLUGINS_BLOCK__\n", (optional_block + "\n") if optional_block else "")

    for key in REQUIRED_KEYS:
        token = f"__{key}__"
        value = env[key].strip()
        if key == "DISCOURSE_SMTP_ENABLE_START_TLS":
            value = value.lower()
        rendered = rendered.replace(token, _yaml_double_quote_escape(value))

    unresolved = re.findall(r"__[A-Z0-9_]+__", rendered)
    if unresolved:
        raise ValueError(f"Unresolved template tokens remained: {sorted(set(unresolved))}")

    return rendered


def write_restricted(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC
    fd = os.open(path, flags, stat.S_IRUSR | stat.S_IWUSR)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(content)
    finally:
        os.chmod(path, stat.S_IRUSR | stat.S_IWUSR)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--env-file", type=Path, required=True, help="Path to operator .env file")
    parser.add_argument(
        "--mode",
        choices=sorted(TEMPLATES),
        default="standalone",
        help="Container networking/TLS layout",
    )
    parser.add_argument(
        "--enable-ai-plugin",
        action="store_true",
        help="Include official discourse-ai plugin for optional AI moderation",
    )
    parser.add_argument("--output", type=Path, required=True, help="Destination containers/app.yml path")
    args = parser.parse_args(argv)

    env = parse_env_file(args.env_file)
    rendered = render_app_yml(env, mode=args.mode, enable_ai_plugin=args.enable_ai_plugin)
    write_restricted(args.output, rendered)
    print(f"Wrote hardened Discourse config ({args.mode}) to {args.output} with mode 0600.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
