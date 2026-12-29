/*
 * Interpreter of the time bytecode fullmag_time_expr.v1 for host code (C, C++,
 * CUDA host side).
 *
 * Contract: docs/specs/mask-function-v1.md, section 4. The Rust interpreter
 * fullmag_expr::eval_time_program implements the same opcode table; the
 * runner checks that FULLMAG_TIME_EXPRESSION_VERSION equals
 * fullmag_expr::TIME_PROGRAM_VERSION at build time and compares both
 * interpreters on every uploaded program. A malformed program evaluates to NaN.
 */
#ifndef FULLMAG_TIME_EXPRESSION_H
#define FULLMAG_TIME_EXPRESSION_H

#include <math.h>
#include <stdint.h>

#define FULLMAG_TIME_EXPRESSION_VERSION 1
#define FULLMAG_TIME_EXPRESSION_MAX_STACK 64
#define FULLMAG_TIME_EXPRESSION_MAX_WORDS 65536

enum {
    FULLMAG_TIME_OP_RETURN = 0,
    FULLMAG_TIME_OP_PUSH = 1,
    FULLMAG_TIME_OP_LOAD_T = 2,
    FULLMAG_TIME_OP_ADD = 3,
    FULLMAG_TIME_OP_SUB = 4,
    FULLMAG_TIME_OP_MUL = 5,
    FULLMAG_TIME_OP_DIV = 6,
    FULLMAG_TIME_OP_POW = 7,
    FULLMAG_TIME_OP_NEG = 8,
    FULLMAG_TIME_OP_SIN = 9,
    FULLMAG_TIME_OP_COS = 10,
    FULLMAG_TIME_OP_TAN = 11,
    FULLMAG_TIME_OP_ASIN = 12,
    FULLMAG_TIME_OP_ACOS = 13,
    FULLMAG_TIME_OP_ATAN = 14,
    FULLMAG_TIME_OP_ATAN2 = 15,
    FULLMAG_TIME_OP_SINH = 16,
    FULLMAG_TIME_OP_COSH = 17,
    FULLMAG_TIME_OP_TANH = 18,
    FULLMAG_TIME_OP_EXP = 19,
    FULLMAG_TIME_OP_LOG = 20,
    FULLMAG_TIME_OP_SQRT = 21,
    FULLMAG_TIME_OP_ABS = 22,
    FULLMAG_TIME_OP_MIN = 23,
    FULLMAG_TIME_OP_MAX = 24,
    FULLMAG_TIME_OP_HEAVISIDE = 25
};

/* Opcode of one word, or -1 when the word is not an opcode. */
static inline int fullmag_time_expression_opcode(double word)
{
    if (!(word >= 0.0 && word <= (double)FULLMAG_TIME_OP_HEAVISIDE) || word != floor(word)) {
        return -1;
    }
    return (int)word;
}

static inline double fullmag_time_binary(int opcode, double left, double right)
{
    double result;
    switch (opcode) {
    case FULLMAG_TIME_OP_ADD: result = left + right; break;
    case FULLMAG_TIME_OP_SUB: result = left - right; break;
    case FULLMAG_TIME_OP_MUL: result = left * right; break;
    case FULLMAG_TIME_OP_DIV: result = left / right; break;
    case FULLMAG_TIME_OP_POW: result = pow(left, right); break;
    case FULLMAG_TIME_OP_ATAN2: result = atan2(left, right); break;
    case FULLMAG_TIME_OP_MIN: result = fmin(left, right); break;
    default: result = fmax(left, right); break;
    }
    return result;
}

static inline double fullmag_time_unary(int opcode, double value)
{
    switch (opcode) {
    case FULLMAG_TIME_OP_NEG: value = -value; break;
    case FULLMAG_TIME_OP_SIN: value = sin(value); break;
    case FULLMAG_TIME_OP_COS: value = cos(value); break;
    case FULLMAG_TIME_OP_TAN: value = tan(value); break;
    case FULLMAG_TIME_OP_ASIN: value = asin(value); break;
    case FULLMAG_TIME_OP_ACOS: value = acos(value); break;
    case FULLMAG_TIME_OP_ATAN: value = atan(value); break;
    case FULLMAG_TIME_OP_SINH: value = sinh(value); break;
    case FULLMAG_TIME_OP_COSH: value = cosh(value); break;
    case FULLMAG_TIME_OP_TANH: value = tanh(value); break;
    case FULLMAG_TIME_OP_EXP: value = exp(value); break;
    case FULLMAG_TIME_OP_LOG: value = log(value); break;
    case FULLMAG_TIME_OP_SQRT: value = sqrt(value); break;
    case FULLMAG_TIME_OP_HEAVISIDE:
        value = !isfinite(value) ? NAN : value == 0.0 ? 0.5 : value > 0.0 ? 1.0 : 0.0;
        break;
    default: value = fabs(value); break;
    }
    return value;
}

/* The optional second stack carries the other end of an interval with
 * no binary64 time strictly inside it. The scalar path needs only one. */
static inline double fullmag_time_expression_eval_impl(
    const double *code, uint64_t len, double t_s, double *peer, double other_s)
{
    double stack[FULLMAG_TIME_EXPRESSION_MAX_STACK];
    uint64_t depth = 0;
    uint64_t cursor = 0;
    if (code == 0) {
        return NAN;
    }
    while (cursor < len) {
        const int opcode = fullmag_time_expression_opcode(code[cursor]);
        cursor += 1;
        if (opcode < 0) {
            return NAN;
        }
        switch (opcode) {
        case FULLMAG_TIME_OP_RETURN:
            return depth == 1 && cursor == len ? stack[0] : NAN;
        case FULLMAG_TIME_OP_PUSH:
        case FULLMAG_TIME_OP_LOAD_T:
            if (depth == FULLMAG_TIME_EXPRESSION_MAX_STACK) {
                return NAN;
            }
            if (opcode == FULLMAG_TIME_OP_PUSH) {
                if (cursor == len) {
                    return NAN;
                }
                stack[depth] = code[cursor];
                cursor += 1;
            } else {
                stack[depth] = t_s;
            }
            if (peer) {
                peer[depth] = opcode == FULLMAG_TIME_OP_PUSH ? stack[depth] : other_s;
            }
            depth += 1;
            break;
        case FULLMAG_TIME_OP_ADD:
        case FULLMAG_TIME_OP_SUB:
        case FULLMAG_TIME_OP_MUL:
        case FULLMAG_TIME_OP_DIV:
        case FULLMAG_TIME_OP_POW:
        case FULLMAG_TIME_OP_ATAN2:
        case FULLMAG_TIME_OP_MIN:
        case FULLMAG_TIME_OP_MAX: {
            if (depth < 2) {
                return NAN;
            }
            depth -= 1;
            stack[depth - 1] = fullmag_time_binary(opcode, stack[depth - 1], stack[depth]);
            if (peer) {
                peer[depth - 1] = fullmag_time_binary(opcode, peer[depth - 1], peer[depth]);
            }
            break;
        }
        default: {
            if (depth < 1) {
                return NAN;
            }
            if (peer && opcode == FULLMAG_TIME_OP_HEAVISIDE) {
                const double a = stack[depth - 1];
                const double b = peer[depth - 1];
                if (!isfinite(a) || !isfinite(b) || (a == 0.0 && b == 0.0) ||
                    (a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0)) {
                    return NAN;
                }
                /* Preserve this branch through nested Heaviside terms. */
                peer[depth - 1] = stack[depth - 1] =
                    fullmag_time_unary(opcode, a == 0.0 ? b : a);
            } else {
                stack[depth - 1] = fullmag_time_unary(opcode, stack[depth - 1]);
                if (peer) {
                    peer[depth - 1] = fullmag_time_unary(opcode, peer[depth - 1]);
                }
            }
            break;
        }
        }
    }
    return NAN;
}

/* Value of the program at time t_s; NaN when the program is malformed. */
static inline double fullmag_time_expression_eval(
    const double *code, uint64_t len, double t_s)
{
    return fullmag_time_expression_eval_impl(code, len, t_s, 0, 0.0);
}

/* One-sided value of a drive with switches at both adjacent times. */
static inline double fullmag_time_expression_eval_adjacent(
    const double *code, uint64_t len, double t_s, double other_s)
{
    double peer[FULLMAG_TIME_EXPRESSION_MAX_STACK];
    if (!isfinite(t_s) || !isfinite(other_s) ||
        nextafter(fmin(t_s, other_s), INFINITY) != fmax(t_s, other_s)) {
        return NAN;
    }
    return fullmag_time_expression_eval_impl(code, len, t_s, peer, other_s);
}

/* Structure of a program: 1 when it is well formed and reads t, 0 when it is
 * well formed and constant, -1 when it is malformed (unknown opcode, missing
 * operand, stack underflow or overflow, no final RETURN, trailing words, too
 * many words). */
static inline int fullmag_time_expression_reads_t(const double *code, uint64_t len)
{
    uint64_t depth = 0;
    uint64_t cursor = 0;
    int reads_t = 0;
    if (code == 0 || len == 0 || len > FULLMAG_TIME_EXPRESSION_MAX_WORDS) {
        return -1;
    }
    while (cursor < len) {
        const int opcode = fullmag_time_expression_opcode(code[cursor]);
        cursor += 1;
        if (opcode < 0) {
            return -1;
        }
        if (opcode == FULLMAG_TIME_OP_RETURN) {
            return depth == 1 && cursor == len ? reads_t : -1;
        }
        if (opcode == FULLMAG_TIME_OP_PUSH || opcode == FULLMAG_TIME_OP_LOAD_T) {
            if (depth == FULLMAG_TIME_EXPRESSION_MAX_STACK) {
                return -1;
            }
            if (opcode == FULLMAG_TIME_OP_PUSH) {
                if (cursor == len) {
                    return -1;
                }
                cursor += 1;
            } else {
                reads_t = 1;
            }
            depth += 1;
        } else if (opcode == FULLMAG_TIME_OP_ADD || opcode == FULLMAG_TIME_OP_SUB ||
                   opcode == FULLMAG_TIME_OP_MUL || opcode == FULLMAG_TIME_OP_DIV ||
                   opcode == FULLMAG_TIME_OP_POW || opcode == FULLMAG_TIME_OP_ATAN2 ||
                   opcode == FULLMAG_TIME_OP_MIN || opcode == FULLMAG_TIME_OP_MAX) {
            if (depth < 2) {
                return -1;
            }
            depth -= 1;
        } else if (depth < 1) {
            return -1;
        }
    }
    return -1;
}

#endif /* FULLMAG_TIME_EXPRESSION_H */
