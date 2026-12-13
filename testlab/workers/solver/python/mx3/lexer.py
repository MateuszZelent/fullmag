"""Go-subset lexer with Automatic Semicolon Insertion (ASI) for MuMax3 (.mx3) scripts."""

from __future__ import annotations

from dataclasses import dataclass

from .ast_nodes import Mx3SyntaxError

_KEYWORDS = frozenset({"for", "if", "else"})

_TWO_CHAR_OPS = frozenset({
    ":=",
    "+=",
    "-=",
    "++",
    "--",
    "==",
    "!=",
    "<=",
    ">=",
    "&&",
    "||",
})

_ONE_CHAR_OPS = frozenset({"+", "-", "*", "/", "<", ">", "!", "="})
_PUNCT_CHARS = frozenset({"(", ")", "[", "]", "{", "}", ",", "."})

_ASI_KINDS = frozenset({"IDENT", "INT", "FLOAT", "STRING"})
_ASI_TEXTS = frozenset({"++", "--", ")", "]", "}"})


@dataclass(frozen=True)
class Token:
    """Lexical token produced by :func:`tokenize`."""

    kind: str
    text: str
    line: int
    col: int


def _is_ident_start(ch: str) -> bool:
    return ch == "_" or ch.isalpha()


def _is_ident_part(ch: str) -> bool:
    return ch == "_" or ch.isalpha() or ch.isdigit()


def _is_ascii_digit(ch: str) -> bool:
    return "0" <= ch <= "9"


def _should_insert_asi(last_token: Token | None) -> bool:
    if last_token is None:
        return False
    return last_token.kind in _ASI_KINDS or last_token.text in _ASI_TEXTS


def tokenize(source: str) -> list[Token]:
    """Tokenize a MuMax3 script using Go's lexical and ASI rules."""
    src = source.replace("\r\n", "\n").replace("\r", "\n")
    n = len(src)
    idx = 0
    line = 1
    col = 1
    tokens: list[Token] = []
    last_token: Token | None = None

    def emit(kind: str, text: str, tok_line: int, tok_col: int) -> None:
        nonlocal last_token
        tok = Token(kind=kind, text=text, line=tok_line, col=tok_col)
        tokens.append(tok)
        last_token = tok

    def maybe_emit_asi(semi_line: int, semi_col: int) -> None:
        if _should_insert_asi(last_token):
            emit("SEMI", ";", semi_line, semi_col)

    while idx < n:
        ch = src[idx]

        if ch in (" ", "\t"):
            idx += 1
            col += 1
            continue

        if ch == "\n":
            maybe_emit_asi(line, col)
            idx += 1
            line += 1
            col = 1
            continue

        # Line comment: // ... (do not consume the trailing newline)
        if ch == "/" and idx + 1 < n and src[idx + 1] == "/":
            idx += 2
            col += 2
            while idx < n and src[idx] != "\n":
                idx += 1
                col += 1
            continue

        # Block comment: /* ... */ (a newline inside acts like a line break for ASI)
        if ch == "/" and idx + 1 < n and src[idx + 1] == "*":
            start_line, start_col = line, col
            idx += 2
            col += 2
            saw_newline = False
            closed = False
            while idx < n:
                c = src[idx]
                if c == "*" and idx + 1 < n and src[idx + 1] == "/":
                    idx += 2
                    col += 2
                    closed = True
                    break
                if c == "\n":
                    if not saw_newline:
                        maybe_emit_asi(line, col)
                        saw_newline = True
                    idx += 1
                    line += 1
                    col = 1
                else:
                    idx += 1
                    col += 1
            if not closed:
                raise Mx3SyntaxError("unterminated block comment", start_line, start_col)
            continue

        # Interpreted string literal: "..."
        if ch == '"':
            start_idx = idx
            start_line, start_col = line, col
            idx += 1
            col += 1
            closed = False
            while idx < n:
                c = src[idx]
                if c == "\n":
                    raise Mx3SyntaxError("unterminated string literal", start_line, start_col)
                if c == "\\":
                    if idx + 1 >= n or src[idx + 1] == "\n":
                        raise Mx3SyntaxError("unterminated string literal", start_line, start_col)
                    idx += 2
                    col += 2
                    continue
                if c == '"':
                    idx += 1
                    col += 1
                    closed = True
                    break
                idx += 1
                col += 1
            if not closed:
                raise Mx3SyntaxError("unterminated string literal", start_line, start_col)
            emit("STRING", src[start_idx:idx], start_line, start_col)
            continue

        # Raw string literal: `...`
        if ch == "`":
            start_idx = idx
            start_line, start_col = line, col
            idx += 1
            col += 1
            closed = False
            while idx < n:
                c = src[idx]
                if c == "`":
                    idx += 1
                    col += 1
                    closed = True
                    break
                if c == "\n":
                    idx += 1
                    line += 1
                    col = 1
                else:
                    idx += 1
                    col += 1
            if not closed:
                raise Mx3SyntaxError("unterminated raw string literal", start_line, start_col)
            emit("STRING", src[start_idx:idx], start_line, start_col)
            continue

        # Number literal: INT or FLOAT (including leading `.digit` and trailing `digit.`)
        if _is_ascii_digit(ch) or (ch == "." and idx + 1 < n and _is_ascii_digit(src[idx + 1])):
            start_idx = idx
            start_line, start_col = line, col
            is_float = False

            if ch == "0" and idx + 1 < n and src[idx + 1] in ("x", "X", "b", "B", "o", "O"):
                raise Mx3SyntaxError(
                    "non-decimal integer literals are not supported in MuMax3",
                    start_line,
                    start_col,
                )

            if ch == ".":
                is_float = True
                idx += 1
                col += 1
                while idx < n and _is_ascii_digit(src[idx]):
                    idx += 1
                    col += 1
            else:
                while idx < n and _is_ascii_digit(src[idx]):
                    idx += 1
                    col += 1
                if idx < n and src[idx] == ".":
                    is_float = True
                    idx += 1
                    col += 1
                    while idx < n and _is_ascii_digit(src[idx]):
                        idx += 1
                        col += 1

            if idx < n and src[idx] in ("e", "E"):
                is_float = True
                idx += 1
                col += 1
                if idx < n and src[idx] in ("+", "-"):
                    idx += 1
                    col += 1
                if idx >= n or not _is_ascii_digit(src[idx]):
                    raise Mx3SyntaxError("malformed exponent in float literal", start_line, start_col)
                while idx < n and _is_ascii_digit(src[idx]):
                    idx += 1
                    col += 1

            lexeme = src[start_idx:idx]
            emit("FLOAT" if is_float else "INT", lexeme, start_line, start_col)
            continue

        # Identifier or case-sensitive keyword
        if _is_ident_start(ch):
            start_idx = idx
            start_line, start_col = line, col
            idx += 1
            col += 1
            while idx < n and _is_ident_part(src[idx]):
                idx += 1
                col += 1
            word = src[start_idx:idx]
            kind = "KEYWORD" if word in _KEYWORDS else "IDENT"
            emit(kind, word, start_line, start_col)
            continue

        # Semicolon
        if ch == ";":
            emit("SEMI", ";", line, col)
            idx += 1
            col += 1
            continue

        # Two-character operators (and explicit rejection of unsupported Go compound assigns)
        if idx + 1 < n:
            two = src[idx : idx + 2]
            if two in _TWO_CHAR_OPS:
                emit("OP", two, line, col)
                idx += 2
                col += 2
                continue
            if two in ("*=", "/=", "%="):
                raise Mx3SyntaxError(f"operator '{two}' is not allowed in MuMax3", line, col)

        if ch in _ONE_CHAR_OPS:
            emit("OP", ch, line, col)
            idx += 1
            col += 1
            continue

        if ch in _PUNCT_CHARS:
            emit("PUNCT", ch, line, col)
            idx += 1
            col += 1
            continue

        raise Mx3SyntaxError(f"unexpected character {ch!r}", line, col)

    maybe_emit_asi(line, col)
    return tokens


__all__ = ["Token", "tokenize"]
