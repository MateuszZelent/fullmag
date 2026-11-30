"""Unit tests for the MuMax3 (.mx3) AST nodes, lexer, and parser."""

from __future__ import annotations

from dataclasses import FrozenInstanceError
from pathlib import Path
import tempfile
import unittest

try:
    from mx3.ast_nodes import (
        AssignStmt,
        BinaryOp,
        BlockStmt,
        CallExpr,
        EmptyStmt,
        ExprStmt,
        FloatLit,
        ForStmt,
        Ident,
        IfStmt,
        IncDecStmt,
        IndexExpr,
        IntLit,
        MethodCallExpr,
        Mx3InterpretError,
        Mx3SyntaxError,
        Program,
        SourceDirective,
        StringLit,
        UnaryOp,
    )
    from mx3.lexer import Token, tokenize
    from mx3.parser import parse_mx3
except ModuleNotFoundError:
    from fullmag.importers.mx3.ast_nodes import (
        AssignStmt,
        BinaryOp,
        BlockStmt,
        CallExpr,
        EmptyStmt,
        ExprStmt,
        FloatLit,
        ForStmt,
        Ident,
        IfStmt,
        IncDecStmt,
        IndexExpr,
        IntLit,
        MethodCallExpr,
        Mx3InterpretError,
        Mx3SyntaxError,
        Program,
        SourceDirective,
        StringLit,
        UnaryOp,
    )
    from fullmag.importers.mx3.lexer import Token, tokenize
    from fullmag.importers.mx3.parser import parse_mx3


class TestAstNodes(unittest.TestCase):
    def test_exceptions_expose_expected_attributes(self) -> None:
        syn = Mx3SyntaxError("bad token", line=3, col=7)
        self.assertEqual(syn.line, 3)
        self.assertEqual(syn.col, 7)
        self.assertEqual(syn.message, "bad token")
        self.assertIn("bad token", str(syn))

        interp = Mx3InterpretError("undefined symbol", line=12)
        self.assertEqual(interp.line, 12)
        self.assertEqual(interp.message, "undefined symbol")
        self.assertIn("undefined symbol", str(interp))

    def test_ast_nodes_are_frozen(self) -> None:
        ident = Ident("Msat", line=1, col=1)
        with self.assertRaises(FrozenInstanceError):
            ident.name = "Aex"  # type: ignore[misc]
        prog = Program(stmts=(EmptyStmt(line=1, col=1),))
        with self.assertRaises(FrozenInstanceError):
            prog.stmts = ()  # type: ignore[misc]


class TestLexer(unittest.TestCase):
    def test_empty_and_comments_only(self) -> None:
        self.assertEqual(tokenize(""), [])
        self.assertEqual(tokenize("  // line comment\n/* block\ncomment */\n"), [])

    def test_go_asi_virtual_semicolons(self) -> None:
        tokens = tokenize("a := 1\nb = a + \n 2\n")
        texts = [t.text for t in tokens]
        self.assertEqual(texts, ["a", ":=", "1", ";", "b", "=", "a", "+", "2", ";"])
        # Trailing token without newline also gets ASI semicolon at EOF.
        eof_tokens = tokenize("x++")
        self.assertEqual([t.text for t in eof_tokens], ["x", "++", ";"])

    def test_go_asi_all_trigger_tokens_and_multiline_block_comment(self) -> None:
        src = (
            "a := 1\n"
            "b := 2.0\n"
            'c := "hi"\n'
            "a++\n"
            "a--\n"
            "f()\n"
            "v[0]\n"
            "if true {\n"
            "x = 1\n"
            "}\n"
            "y = 1 /* multi\nline */ z = 2\n"
        )
        tokens = tokenize(src)
        semi_count = sum(1 for t in tokens if t.text == ";")
        # a:=1; b:=2.0; c:="hi"; a++; a--; f(); v[0]; x=1; }; y=1; z=2;
        self.assertEqual(semi_count, 11)

        # Single-line block comment does NOT trigger ASI.
        inline_comment = tokenize("x := 1 /* inline */ + 2")
        self.assertEqual([t.text for t in inline_comment], ["x", ":=", "1", "+", "2", ";"])

    def test_keywords_are_case_sensitive(self) -> None:
        tokens = tokenize("for if else For IF Else true false")
        kinds = [(t.kind, t.text) for t in tokens if t.text != ";"]
        self.assertEqual(
            kinds,
            [
                ("KEYWORD", "for"),
                ("KEYWORD", "if"),
                ("KEYWORD", "else"),
                ("IDENT", "For"),
                ("IDENT", "IF"),
                ("IDENT", "Else"),
                ("IDENT", "true"),
                ("IDENT", "false"),
            ],
        )

    def test_number_literals(self) -> None:
        tokens = tokenize("0 42 .1 0. 1. 1e-3 800e3 1.5E+2")
        pairs = [(t.kind, t.text) for t in tokens if t.text != ";"]
        self.assertEqual(
            pairs,
            [
                ("INT", "0"),
                ("INT", "42"),
                ("FLOAT", ".1"),
                ("FLOAT", "0."),
                ("FLOAT", "1."),
                ("FLOAT", "1e-3"),
                ("FLOAT", "800e3"),
                ("FLOAT", "1.5E+2"),
            ],
        )

    def test_invalid_numbers_raise_syntax_error(self) -> None:
        for bad in ("1e", "1e+", "0x10", "0b101"):
            with self.subTest(bad=bad):
                with self.assertRaises(Mx3SyntaxError):
                    parse_mx3(bad)

    def test_string_literals_preserve_raw_interior_like_lit_go(self) -> None:
        src = r'a := "hello\n\"world\""; b := `raw\t"line1' + '\nline2`'
        tokens = tokenize(src)
        strings = [t for t in tokens if t.kind == "STRING"]
        self.assertEqual(len(strings), 2)
        prog = parse_mx3(src)
        s1 = prog.stmts[0]
        s2 = prog.stmts[1]
        assert isinstance(s1, AssignStmt) and isinstance(s1.value, StringLit)
        assert isinstance(s2, AssignStmt) and isinstance(s2.value, StringLit)
        # Raw interior without strconv.Unquote: \n stays two chars '\' and 'n'.
        self.assertEqual(s1.value.value, r'hello\n\"world\"')
        self.assertEqual(s2.value.value, 'raw\\t"line1\nline2')

    def test_unterminated_string_or_comment_raises(self) -> None:
        for bad in ('a := "unterminated', 'a := "line\nbreak"', "/* unclosed", "a := `unclosed"):
            with self.subTest(bad=bad):
                with self.assertRaises(Mx3SyntaxError):
                    tokenize(bad)

    def test_all_operators_and_punctuation(self) -> None:
        src = "a := 1; a = 2; a += 2; a -= 1; a++; a--; b := (1 == 2) != (3 <= 4 && 5 >= 6 || !false) + - * / < > , . [0] {}"
        tokens = tokenize(src)
        self.assertTrue(all(isinstance(t, Token) for t in tokens))
        texts = {t.text for t in tokens}
        for expected in (":=", "+=", "-=", "++", "--", "==", "!=", "<=", ">=", "&&", "||", "+", "-", "*", "/", "<", ">", "!", "=", "(", ")", "[", "]", "{", "}", ",", ".", ";"):
            self.assertIn(expected, texts)


class TestParser(unittest.TestCase):
    def test_assignments_and_incdec(self) -> None:
        prog = parse_mx3("a := 1; a = 2; a += 3; a -= 1; a++; a--; ;;")
        self.assertEqual(len(prog.stmts), 8)
        self.assertIsInstance(prog.stmts[0], AssignStmt)
        self.assertIsInstance(prog.stmts[1], AssignStmt)
        self.assertIsInstance(prog.stmts[2], AssignStmt)
        self.assertIsInstance(prog.stmts[3], AssignStmt)
        self.assertIsInstance(prog.stmts[4], IncDecStmt)
        self.assertIsInstance(prog.stmts[5], IncDecStmt)
        self.assertIsInstance(prog.stmts[6], EmptyStmt)
        self.assertIsInstance(prog.stmts[7], EmptyStmt)

    def test_for_loops_all_variants(self) -> None:
        prog = parse_mx3(
            "for i := 0; i < 10; i++ { x = i }\n"
            "for i < 20 { i += 2 }\n"
            "for { x = 1 }\n"
            "for ; i < 30; { i++ }\n"
            "for ;; { x = 2 }\n"
        )
        self.assertEqual(len(prog.stmts), 5)
        f0, f1, f2, f3, f4 = prog.stmts
        assert isinstance(f0, ForStmt)
        self.assertIsInstance(f0.init, AssignStmt)
        self.assertIsInstance(f0.cond, BinaryOp)
        self.assertIsInstance(f0.post, IncDecStmt)

        assert isinstance(f1, ForStmt)
        self.assertIsNone(f1.init)
        self.assertIsInstance(f1.cond, BinaryOp)
        self.assertIsNone(f1.post)

        assert isinstance(f2, ForStmt)
        self.assertIsNone(f2.init)
        self.assertIsNone(f2.cond)
        self.assertIsNone(f2.post)

        assert isinstance(f3, ForStmt)
        self.assertIsNone(f3.init)
        self.assertIsInstance(f3.cond, BinaryOp)
        self.assertIsNone(f3.post)

        assert isinstance(f4, ForStmt)
        self.assertIsNone(f4.init)
        self.assertIsNone(f4.cond)
        self.assertIsNone(f4.post)

    def test_if_else_if_else_chains(self) -> None:
        prog = parse_mx3(
            "if a == 1 {\n"
            "  x = 1\n"
            "} else if a == 2 {\n"
            "  x = 2\n"
            "} else {\n"
            "  x = 3\n"
            "}\n"
        )
        self.assertEqual(len(prog.stmts), 1)
        stmt = prog.stmts[0]
        assert isinstance(stmt, IfStmt)
        self.assertIsInstance(stmt.then_block, BlockStmt)
        self.assertIsInstance(stmt.else_branch, IfStmt)
        assert isinstance(stmt.else_branch, IfStmt)
        self.assertIsInstance(stmt.else_branch.else_branch, BlockStmt)

    def test_postfix_chains_and_precedence(self) -> None:
        prog = parse_mx3("v := a.B().C(1, 2)[0]\nr := -1 + 2 * 3 / 4 == 0.5 && !false || true")
        s0, s1 = prog.stmts
        assert isinstance(s0, AssignStmt)
        self.assertIsInstance(s0.value, IndexExpr)
        assert isinstance(s0.value, IndexExpr)
        self.assertIsInstance(s0.value.target, MethodCallExpr)
        assert isinstance(s0.value.target, MethodCallExpr)
        self.assertIsInstance(s0.value.target.receiver, MethodCallExpr)

        assert isinstance(s1, AssignStmt)
        self.assertIsInstance(s1.value, BinaryOp)
        assert isinstance(s1.value, BinaryOp)
        self.assertEqual(s1.value.op, "||")

    def test_multiline_expressions_matching_go_asi(self) -> None:
        src = (
            "torque := Vector(\n"
            "    STTorque.hostCopy().Get(0, 0, 0, 0),\n"
            "    STTorque.hostCopy().Get(1, 0, 0, 0),\n"
            "    1 +\n"
            "    2)\n"
        )
        prog = parse_mx3(src)
        self.assertEqual(len(prog.stmts), 1)
        stmt = prog.stmts[0]
        assert isinstance(stmt, AssignStmt)
        self.assertIsInstance(stmt.value, CallExpr)
        assert isinstance(stmt.value, CallExpr)
        self.assertEqual(len(stmt.value.args), 3)

    def test_rejects_disallowed_mumax3_syntax(self) -> None:
        invalid_cases = [
            "x := +1",
            "x = +a",
            "f()(x)",
            "x := a.Field",
            "a.Field = 1",
            "a[0] = 1",
            "x *= 2",
            "x /= 2",
            "1++",
            "y := x++",
            "++x",
            "a, b := 1, 2",
            "if true\n{\n x = 1\n}",
            "if true {\n x = 1\n}\nelse {\n x = 2\n}",
            "for i := 0; i < 3; j := 1 {}",
            "for i := 0 {}",
            "return 1",
            "func foo() {}",
        ]
        for bad in invalid_cases:
            with self.subTest(bad=bad):
                with self.assertRaises(Mx3SyntaxError):
                    parse_mx3(bad)

    def test_source_directive_modes_and_security(self) -> None:
        # Unresolved when resolve_source_directives=False or source_path is None
        prog_no_resolve = parse_mx3('source("sub.mx3")', resolve_source_directives=False)
        self.assertEqual(prog_no_resolve.stmts, (SourceDirective(path="sub.mx3", line=1, col=1),))

        prog_no_path = parse_mx3('source("sub.mx3")')
        self.assertEqual(prog_no_path.stmts, (SourceDirective(path="sub.mx3", line=1, col=1),))

        # Case-sensitive: Source("sub.mx3") is NOT a source directive
        prog_wrong_case = parse_mx3('Source("sub.mx3")')
        self.assertIsInstance(prog_wrong_case.stmts[0], ExprStmt)
        assert isinstance(prog_wrong_case.stmts[0], ExprStmt)
        self.assertIsInstance(prog_wrong_case.stmts[0].expr, CallExpr)

        # Invalid arguments to source()
        for bad_source in ("source()", 'source("a", "b")', "source(x)", 'y := source("a")'):
            with self.subTest(bad_source=bad_source):
                with self.assertRaises(Mx3SyntaxError):
                    parse_mx3(bad_source)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            inc = root / "inc.mx3"
            inc.write_text("included_var := 42\n", encoding="utf-8")
            main = root / "main.mx3"

            # Valid include splices statements into enclosing scope
            prog = parse_mx3('source("inc.mx3")\nx := included_var', source_path=main)
            self.assertEqual(len(prog.stmts), 2)
            self.assertIsInstance(prog.stmts[0], AssignStmt)
            assert isinstance(prog.stmts[0], AssignStmt)
            self.assertEqual(prog.stmts[0].target, "included_var")

            # Missing file emits SourceDirective cleanly
            prog_missing = parse_mx3('source("does_not_exist.mx3")', source_path=main)
            self.assertEqual(len(prog_missing.stmts), 1)
            self.assertIsInstance(prog_missing.stmts[0], SourceDirective)

            # Path traversal outside parent blocked
            outside = root.parent / "outside_test_escape.mx3"
            with self.assertRaises(Mx3SyntaxError):
                parse_mx3(f'source("../{outside.name}")', source_path=main)
            with self.assertRaises(Mx3SyntaxError):
                parse_mx3('source("/etc/passwd")', source_path=main)

            # Symlink escape blocked
            outside_target = Path(tempfile.mkdtemp()) / "secret.mx3"
            outside_target.write_text("secret := 1\n", encoding="utf-8")
            symlink_path = root / "link.mx3"
            symlink_path.symlink_to(outside_target)
            with self.assertRaises(Mx3SyntaxError):
                parse_mx3('source("link.mx3")', source_path=main)

            # Cycle detection
            cyc_a = root / "cyc_a.mx3"
            cyc_b = root / "cyc_b.mx3"
            cyc_a.write_text('source("cyc_b.mx3")\n', encoding="utf-8")
            cyc_b.write_text('source("cyc_a.mx3")\n', encoding="utf-8")
            with self.assertRaises(Mx3SyntaxError):
                parse_mx3(cyc_a.read_text(encoding="utf-8"), source_path=cyc_a)


if __name__ == "__main__":
    unittest.main()
