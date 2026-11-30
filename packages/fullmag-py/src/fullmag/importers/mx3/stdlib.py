"""MuMax3 scripting standard library functions, constants, and integer casts."""

from __future__ import annotations

from dataclasses import dataclass
from decimal import Decimal, localcontext
import math
import random
import re
import time
from typing import Any, Callable, Sequence

_INT64_LIMIT = 1 << 63
_TWO_POW_52 = 4503599627370496.0  # 2**52

# 60-digit constants for high-precision pure-Python Bessel evaluation
_PI_DEC = Decimal("3.14159265358979323846264338327950288419716939937510582097494459")
_GAMMA_DEC = Decimal("0.57721566490153286060651209008240243104215933593992359880576723")

_DEFAULT_RNG_STATE: dict[str, Any] = {}

_SPRINTF_RE = re.compile(r"%([-+# 0]*)(\d+|\*)?(?:\.(\d+|\*))?([%bcdeEfFgGoqstvxX])")

# Pure functions whose symbolic arguments should be lifted via symbolic_lift(key, args)
_SYMBOLIC_MATH_FUNCS = frozenset({
    "abs",
    "acos",
    "acosh",
    "asin",
    "asinh",
    "atan",
    "atan2",
    "atanh",
    "cbrt",
    "ceil",
    "cos",
    "cosh",
    "erf",
    "erfc",
    "exp",
    "exp2",
    "expm1",
    "floor",
    "gamma",
    "heaviside",
    "hypot",
    "ilogb",
    "int",
    "isinf",
    "isnan",
    "j0",
    "j1",
    "jn",
    "ldexp",
    "log",
    "log10",
    "log1p",
    "log2",
    "logb",
    "max",
    "min",
    "mod",
    "norm",
    "pow",
    "pow10",
    "remainder",
    "round",
    "sign",
    "sin",
    "sinc",
    "sinh",
    "sqrt",
    "tan",
    "tanh",
    "trunc",
    "y0",
    "y1",
    "yn",
})


@dataclass(frozen=True)
class StdDuration:
    """Lightweight Go `time.Duration` stand-in returned by `since()` and `Time.Sub()`."""

    ns: int

    def Seconds(self) -> float:
        return max(1e-9, self.ns / 1e9)

    def Milliseconds(self) -> int:
        return self.ns // 1_000_000

    def Microseconds(self) -> int:
        return self.ns // 1_000

    def Nanoseconds(self) -> int:
        return self.ns

    def Minutes(self) -> float:
        return self.Seconds() / 60.0

    def Hours(self) -> float:
        return self.Seconds() / 3600.0

    def String(self) -> str:
        return f"{self.Seconds():.6g}s"

    def __str__(self) -> str:
        return self.String()


@dataclass(frozen=True)
class StdTime:
    """Lightweight Go `time.Time` stand-in returned by `now()`."""

    ns: int
    wall_ns: int

    def Sub(self, other: StdTime) -> StdDuration:
        return StdDuration(ns=max(1, self.ns - other.ns))

    def Unix(self) -> int:
        return self.wall_ns // 1_000_000_000

    def UnixNano(self) -> int:
        return self.wall_ns

    def String(self) -> str:
        return f"{self.wall_ns / 1e9:.6f}"

    def __str__(self) -> str:
        return self.String()


def _require_number(x: Any, func_name: str) -> float:
    if isinstance(x, bool) or not isinstance(x, (int, float)):
        raise TypeError(f"{func_name}: expected numeric argument, got {type(x).__name__}")
    return float(x)


def safe_int(x: Any) -> int:
    """Strict MuMax3 `safe_int` (accepts ints or exact integral floats; rejects bool/str/fractional)."""
    if isinstance(x, bool) or not isinstance(x, (int, float)):
        raise TypeError(f"cannot use {type(x).__name__} {x!r} as int")
    if isinstance(x, int):
        return x
    if not math.isfinite(x):
        raise ValueError(f"cannot use {x!r} as int")
    i = int(x)
    if float(i) != x:
        raise ValueError(f"cannot use {x!r} as int")
    return i


def _go_round(x: float) -> float:
    """Go `math.Round`: half-away-from-zero rounding to integral float64."""
    if not math.isfinite(x) or x == 0.0:
        return x
    if abs(x) >= _TWO_POW_52:
        return x
    trunc_val = math.trunc(x)
    if abs(x - trunc_val) >= 0.5:
        return trunc_val + math.copysign(1.0, x)
    return math.copysign(0.0, x) if trunc_val == 0.0 else trunc_val


def fork_int(x: Any) -> int:
    """MateuszZelent/3 fork `int(x)`: 4-ULP snap toward integer, else truncate toward zero."""
    if isinstance(x, bool) or not isinstance(x, (int, float)):
        raise TypeError(f"int({x!r}): expected a finite number")
    if isinstance(x, int):
        if x < -_INT64_LIMIT or x >= _INT64_LIMIT:
            raise ValueError(f"int({x!r}): result outside 64-bit int range")
        return x
    if math.isnan(x) or math.isinf(x):
        raise ValueError(f"int({x!r}): expected a finite number")
    nearest = _go_round(x)
    probe = x
    for _ in range(4):
        if probe == nearest:
            break
        probe = math.nextafter(probe, nearest)
    if probe == nearest:
        x = nearest
    truncated = math.trunc(x)
    if truncated < -_INT64_LIMIT or truncated >= _INT64_LIMIT:
        raise ValueError(f"int({x!r}): result outside 64-bit int range")
    return int(truncated)


def _cbrt(x: Any) -> float:
    v = _require_number(x, "cbrt")
    if not math.isfinite(v) or v == 0.0:
        return v
    y = math.copysign(abs(v) ** (1.0 / 3.0), v)
    # One Newton-Raphson refinement for full float64 accuracy
    y -= (y * y * y - v) / (3.0 * y * y)
    return y


def _ceil(x: Any) -> float:
    v = _require_number(x, "ceil")
    return v if not math.isfinite(v) else float(math.ceil(v))


def _floor(x: Any) -> float:
    v = _require_number(x, "floor")
    return v if not math.isfinite(v) else float(math.floor(v))


def _trunc(x: Any) -> float:
    v = _require_number(x, "trunc")
    return v if not math.isfinite(v) else float(math.trunc(v))


def _exp2(x: Any) -> float:
    v = _require_number(x, "exp2")
    if math.isnan(v):
        return math.nan
    if math.isinf(v):
        return math.inf if v > 0 else 0.0
    try:
        return math.pow(2.0, v)
    except OverflowError:
        return math.inf


def _gamma(x: Any) -> float:
    v = _require_number(x, "gamma")
    if math.isnan(v):
        return math.nan
    if v == 0.0:
        return math.copysign(math.inf, v)
    if math.isinf(v):
        return math.inf if v > 0 else math.nan
    try:
        return math.gamma(v)
    except ValueError:
        return math.nan
    except OverflowError:
        return math.inf


def _logb(x: Any) -> float:
    v = _require_number(x, "logb")
    if math.isnan(v):
        return math.nan
    if v == 0.0:
        return -math.inf
    if math.isinf(v):
        return math.inf
    _, exp = math.frexp(v)
    return float(exp - 1)


def _ilogb(x: Any) -> int:
    v = _require_number(x, "ilogb")
    if math.isnan(v) or math.isinf(v):
        return (1 << 31) - 1
    if v == 0.0:
        return -(1 << 31)
    _, exp = math.frexp(v)
    return exp - 1


def _pow10(n: Any) -> float:
    exp = safe_int(n)
    if exp > 308:
        return math.inf
    if exp < -323:
        return 0.0
    return float(10.0**exp)


def _ldexp(frac: Any, exp: Any) -> float:
    return math.ldexp(_require_number(frac, "ldexp"), safe_int(exp))


def _is_inf(f: Any, sign: Any) -> bool:
    v = _require_number(f, "isInf")
    s = safe_int(sign)
    if s > 0:
        return math.isinf(v) and v > 0
    if s < 0:
        return math.isinf(v) and v < 0
    return math.isinf(v)


def _is_nan(f: Any) -> bool:
    return math.isnan(_require_number(f, "isNaN"))


def _go_max(x: Any, y: Any) -> float:
    vx = _require_number(x, "max")
    vy = _require_number(y, "max")
    if math.isnan(vx) or math.isnan(vy):
        return math.nan
    if vx == 0.0 and vy == 0.0:
        return 0.0 if (math.copysign(1.0, vx) > 0 or math.copysign(1.0, vy) > 0) else -0.0
    return vx if vx >= vy else vy


def _go_min(x: Any, y: Any) -> float:
    vx = _require_number(x, "min")
    vy = _require_number(y, "min")
    if math.isnan(vx) or math.isnan(vy):
        return math.nan
    if vx == 0.0 and vy == 0.0:
        return -0.0 if (math.copysign(1.0, vx) < 0 or math.copysign(1.0, vy) < 0) else 0.0
    return vx if vx <= vy else vy


def _heaviside(x: Any) -> float:
    v = _require_number(x, "heaviside")
    if math.isnan(v):
        return math.nan
    if v > 0.0:
        return 1.0
    if v < 0.0:
        return 0.0
    return 0.5


def _norm(x: Any) -> float:
    v = _require_number(x, "norm")
    return (1.0 / math.sqrt(2.0 * math.pi)) * math.exp(-0.5 * v * v)


def _sinc(x: Any) -> float:
    v = _require_number(x, "sinc")
    if v == 0.0:
        return 1.0
    return math.sin(v) / v


def _sign(x: Any) -> float:
    v = _require_number(x, "Sign")
    if math.isnan(v):
        return math.nan
    if v > 0.0:
        return 1.0
    if v < 0.0:
        return -1.0
    return 0.0


def _sin_cos_dec(angle: Decimal) -> tuple[Decimal, Decimal]:
    """Compute (sin(angle), cos(angle)) in the active Decimal context."""
    two_pi = Decimal(2) * _PI_DEC
    x = angle % two_pi
    if x > _PI_DEC:
        x -= two_pi

    # Taylor series for sin(x) and cos(x) with |x| <= pi
    x2 = x * x
    sin_sum = x
    cos_sum = Decimal(1)
    sin_term = x
    cos_term = Decimal(1)
    k = 1
    eps = Decimal("1e-50")
    while abs(sin_term) > eps or abs(cos_term) > eps:
        cos_term = -cos_term * x2 / Decimal((2 * k - 1) * (2 * k))
        sin_term = -sin_term * x2 / Decimal((2 * k) * (2 * k + 1))
        cos_sum += cos_term
        sin_sum += sin_term
        k += 1
    return sin_sum, cos_sum


def _hankel_asymptotic(xd: Decimal, nu: int) -> tuple[float, float]:
    """Evaluate (J_nu(x), Y_nu(x)) for large x > 30 via Hankel asymptotic series."""
    eight_x = Decimal(8) * xd
    mu = Decimal(4 * nu * nu)
    p_sum = Decimal(1)
    q_sum = Decimal(0)
    term = Decimal(1)
    for m in range(1, 56):
        factor = (mu - Decimal((2 * m - 1) ** 2)) / (Decimal(m) * eight_x)
        next_term = term * factor
        if abs(next_term) > abs(term) and m > 10:
            break
        term = next_term
        if m % 2 == 1:
            q_sum += term if ((m - 1) // 2) % 2 == 0 else -term
        else:
            p_sum += term if (m // 2) % 2 == 0 else -term
        if abs(term) < Decimal("1e-35"):
            break
    chi = xd - Decimal(2 * nu + 1) * _PI_DEC / Decimal(4)
    sin_c, cos_c = _sin_cos_dec(chi)
    scale = (Decimal(2) / (_PI_DEC * xd)).sqrt()
    j_val = scale * (p_sum * cos_c - q_sum * sin_c)
    y_val = scale * (p_sum * sin_c + q_sum * cos_c)
    return float(j_val), float(y_val)


def _bessel_j0_y0_pos(x: float) -> tuple[float, float]:
    """Compute (J0(x), Y0(x)) for finite x > 0 to full float64 precision."""
    with localcontext() as ctx:
        ctx.prec = 60
        xd = Decimal(str(x))
        if x > 30.0:
            return _hankel_asymptotic(xd, 0)
        half_x = xd / Decimal(2)
        z = -(half_x * half_x)
        term = Decimal(1)
        j0_sum = Decimal(1)
        y0_series = Decimal(0)
        harmonic = Decimal(0)
        k = 1
        eps = Decimal("1e-52")
        while True:
            term = term * z / Decimal(k * k)
            harmonic += Decimal(1) / Decimal(k)
            j0_sum += term
            y0_series -= term * harmonic
            if abs(term) < eps and abs(term * harmonic) < eps:
                break
            k += 1
        ln_half_x = half_x.ln()
        y0_val = (Decimal(2) / _PI_DEC) * ((ln_half_x + _GAMMA_DEC) * j0_sum + y0_series)
        return float(j0_sum), float(y0_val)


def _bessel_j1_y1_pos(x: float) -> tuple[float, float]:
    """Compute (J1(x), Y1(x)) for finite x > 0 to full float64 precision."""
    with localcontext() as ctx:
        ctx.prec = 60
        xd = Decimal(str(x))
        if x > 30.0:
            return _hankel_asymptotic(xd, 1)
        half_x = xd / Decimal(2)
        z = -(half_x * half_x)
        term = Decimal(1)
        j1_series = Decimal(1)
        h_k = Decimal(0)
        h_k1 = Decimal(1)
        y1_series = h_k + h_k1  # k = 0 term
        k = 1
        eps = Decimal("1e-52")
        while True:
            term = term * z / Decimal(k * (k + 1))
            h_k = h_k1
            h_k1 = h_k1 + Decimal(1) / Decimal(k + 1)
            j1_series += term
            delta_y = term * (h_k + h_k1)
            y1_series += delta_y
            if abs(term) < eps and abs(delta_y) < eps:
                break
            k += 1
        j1_val = half_x * j1_series
        ln_half_x = half_x.ln()
        two_over_pi = Decimal(2) / _PI_DEC
        y1_val = (
            -(two_over_pi / xd)
            + two_over_pi * ((ln_half_x + _GAMMA_DEC) * j1_val - (xd / Decimal(4)) * y1_series)
        )
        return float(j1_val), float(y1_val)


def _j0(x: Any) -> float:
    v = _require_number(x, "j0")
    if math.isnan(v):
        return math.nan
    if v == 0.0:
        return 1.0
    if math.isinf(v):
        return 0.0
    return _bessel_j0_y0_pos(abs(v))[0]


def _j1(x: Any) -> float:
    v = _require_number(x, "j1")
    if math.isnan(v):
        return math.nan
    if v == 0.0:
        return 0.0
    if math.isinf(v):
        return 0.0
    val = _bessel_j1_y1_pos(abs(v))[0]
    return -val if v < 0.0 else val


def _jn(n: Any, x: Any) -> float:
    order = safe_int(n)
    v = _require_number(x, "jn")
    if math.isnan(v):
        return math.nan
    if order == 0:
        return _j0(v)
    if order == 1:
        return _j1(v)
    if order == -1:
        return -_j1(v)

    sign = 1.0
    if order < 0:
        order = -order
        if order % 2 == 1:
            sign = -sign
    if v < 0.0:
        v = -v
        if order % 2 == 1:
            sign = -sign
    if v == 0.0 or math.isinf(v):
        return 0.0

    if order < v:
        j_prev = _j0(v)
        j_curr = _j1(v)
        for k in range(1, order):
            j_next = (2.0 * k / v) * j_curr - j_prev
            j_prev, j_curr = j_curr, j_next
        return sign * j_curr

    # Miller's backward recurrence normalized via Neumann's identity: J0 + 2*sum_{k>=1} J_{2k} = 1
    m_start = order + 40 + int(2.0 * math.sqrt(order))
    if m_start % 2 == 1:
        m_start += 1
    j_next = 0.0
    j_curr = 1e-30
    target = 0.0
    even_sum = 0.0
    j0_unnorm = 0.0
    for k in range(m_start, 0, -1):
        j_prev = (2.0 * k / v) * j_curr - j_next
        if k == order:
            target = j_curr
        if k % 2 == 0:
            even_sum += j_curr
        if abs(j_prev) > 1e100:
            j_prev *= 1e-100
            j_curr *= 1e-100
            target *= 1e-100
            even_sum *= 1e-100
        j_next, j_curr = j_curr, j_prev
    j0_unnorm = j_curr
    scale = j0_unnorm + 2.0 * even_sum
    return sign * (target / scale)


def _y0(x: Any) -> float:
    v = _require_number(x, "y0")
    if math.isnan(v) or v < 0.0:
        return math.nan
    if v == 0.0:
        return -math.inf
    if math.isinf(v):
        return 0.0
    return _bessel_j0_y0_pos(v)[1]


def _y1(x: Any) -> float:
    v = _require_number(x, "y1")
    if math.isnan(v) or v < 0.0:
        return math.nan
    if v == 0.0:
        return -math.inf
    if math.isinf(v):
        return 0.0
    return _bessel_j1_y1_pos(v)[1]


def _yn(n: Any, x: Any) -> float:
    order = safe_int(n)
    v = _require_number(x, "yn")
    if math.isnan(v) or v < 0.0:
        return math.nan
    sign = 1.0
    if order < 0:
        order = -order
        if order % 2 == 1:
            sign = -1.0
    if v == 0.0:
        return -sign * math.inf
    if math.isinf(v):
        return 0.0
    if order == 0:
        return _y0(v)
    if order == 1:
        return sign * _y1(v)
    y_prev, y_curr = _y0(v), _y1(v)
    for k in range(1, order):
        y_next = (2.0 * k / v) * y_curr - y_prev
        if math.isinf(y_next):
            return sign * y_next
        y_prev, y_curr = y_curr, y_next
    return sign * y_curr


def _format_go_value(val: Any) -> str:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, (tuple, list)):
        return "[" + " ".join(_format_go_value(item) for item in val) + "]"
    if isinstance(val, float):
        return f"{val:g}"
    return str(val)


def _go_sprint(*args: Any) -> str:
    """Mimic Go `fmt.Sprint` spacing (spaces between adjacent non-string args)."""
    parts: list[str] = []
    prev_was_str = True
    for idx, arg in enumerate(args):
        is_str = isinstance(arg, str)
        if idx > 0 and not prev_was_str and not is_str:
            parts.append(" ")
        parts.append(_format_go_value(arg))
        prev_was_str = is_str
    return "".join(parts)


def _go_sprintf(fmt: Any, *args: Any) -> str:
    """Bridge common Go `fmt.Sprintf` verbs (`%v`, `%t`, `%d`, `%06d`, `%f`, `%g`, `%s`, etc.)."""
    if not isinstance(fmt, str):
        raise TypeError(f"sprintf: format must be str, got {type(fmt).__name__}")
    out: list[str] = []
    last = 0
    arg_idx = 0

    def next_arg() -> Any:
        nonlocal arg_idx
        if arg_idx >= len(args):
            raise ValueError("sprintf: missing argument for format specifier")
        val = args[arg_idx]
        arg_idx += 1
        return val

    for match in _SPRINTF_RE.finditer(fmt):
        out.append(fmt[last : match.start()])
        last = match.end()
        flags, width, prec, verb = match.groups()

        if verb == "%":
            out.append("%")
            continue

        if width == "*":
            width = str(safe_int(next_arg()))
        if prec == "*":
            prec = str(safe_int(next_arg()))
        val = next_arg()

        spec_prefix = f"%{flags}{width or ''}{'.' + prec if prec is not None else ''}"
        if verb == "v":
            out.append(_format_go_value(val))
        elif verb == "t":
            text = "true" if bool(val) else "false"
            out.append((spec_prefix + "s") % text)
        elif verb in ("s", "q"):
            text = repr(str(val)) if verb == "q" else _format_go_value(val)
            out.append((spec_prefix + "s") % text)
        elif verb == "b":
            out.append(format(safe_int(val) if isinstance(val, (int, float)) else int(val), "b"))
        elif verb in ("d", "i", "o", "x", "X", "c"):
            ival = safe_int(val) if isinstance(val, (int, float)) else int(val)
            py_verb = "d" if verb == "i" else verb
            out.append((spec_prefix + py_verb) % ival)
        else:
            fval = float(val)
            out.append((spec_prefix + verb) % fval)

    out.append(fmt[last:])
    return "".join(out)


def _get_rng(rng_state: dict[str, Any]) -> random.Random:
    rng = rng_state.get("rng")
    if not isinstance(rng, random.Random):
        rng = random.Random(0)
        rng_state["rng"] = rng
    return rng


def _rand_seed(seed: Any, rng_state: dict[str, Any] = _DEFAULT_RNG_STATE) -> None:
    rng_state["rng"] = random.Random(safe_int(seed))


def _rand(rng_state: dict[str, Any] = _DEFAULT_RNG_STATE) -> float:
    return _get_rng(rng_state).random()


def _rand_exp(rng_state: dict[str, Any] = _DEFAULT_RNG_STATE) -> float:
    return _get_rng(rng_state).expovariate(1.0)


def _rand_norm(rng_state: dict[str, Any] = _DEFAULT_RNG_STATE) -> float:
    return _get_rng(rng_state).gauss(0.0, 1.0)


def _rand_int(upper: Any, rng_state: dict[str, Any] = _DEFAULT_RNG_STATE) -> int:
    bound = safe_int(upper)
    if bound <= 0:
        raise ValueError(f"randInt: upper bound must be > 0, got {bound}")
    return _get_rng(rng_state).randrange(bound)


def _now() -> StdTime:
    return StdTime(ns=time.monotonic_ns(), wall_ns=time.time_ns())


def _since(t0: Any) -> StdDuration:
    if isinstance(t0, StdTime):
        return StdDuration(ns=max(1, time.monotonic_ns() - t0.ns))
    if hasattr(t0, "ns"):
        return StdDuration(ns=max(1, time.monotonic_ns() - int(t0.ns)))
    raise TypeError(f"since: expected StdTime from now(), got {type(t0).__name__}")


STDLIB_CONSTS: dict[str, Any] = {
    "true": True,
    "false": False,
    "pi": math.pi,
    "inf": math.inf,
    "mu0": 4.0 * math.pi * 1e-7,
}


STDLIB_FUNCS: dict[str, Callable[..., Any]] = {
    "abs": lambda x: math.fabs(_require_number(x, "abs")),
    "acos": lambda x: math.acos(_require_number(x, "acos")),
    "acosh": lambda x: math.acosh(_require_number(x, "acosh")),
    "asin": lambda x: math.asin(_require_number(x, "asin")),
    "asinh": lambda x: math.asinh(_require_number(x, "asinh")),
    "atan": lambda x: math.atan(_require_number(x, "atan")),
    "atan2": lambda y, x: math.atan2(_require_number(y, "atan2"), _require_number(x, "atan2")),
    "atanh": lambda x: math.atanh(_require_number(x, "atanh")),
    "cbrt": _cbrt,
    "ceil": _ceil,
    "cos": lambda x: math.cos(_require_number(x, "cos")),
    "cosh": lambda x: math.cosh(_require_number(x, "cosh")),
    "erf": lambda x: math.erf(_require_number(x, "erf")),
    "erfc": lambda x: math.erfc(_require_number(x, "erfc")),
    "exp": lambda x: math.exp(_require_number(x, "exp")),
    "exp2": _exp2,
    "expm1": lambda x: math.expm1(_require_number(x, "expm1")),
    "floor": _floor,
    "gamma": _gamma,
    "heaviside": _heaviside,
    "hypot": lambda p, q: math.hypot(_require_number(p, "hypot"), _require_number(q, "hypot")),
    "ilogb": _ilogb,
    "int": fork_int,
    "isinf": _is_inf,
    "isnan": _is_nan,
    "j0": _j0,
    "j1": _j1,
    "jn": _jn,
    "ldexp": _ldexp,
    "log": lambda x: math.log(_require_number(x, "log")),
    "log10": lambda x: math.log10(_require_number(x, "log10")),
    "log1p": lambda x: math.log1p(_require_number(x, "log1p")),
    "log2": lambda x: math.log2(_require_number(x, "log2")),
    "logb": _logb,
    "max": _go_max,
    "min": _go_min,
    "mod": lambda x, y: math.fmod(_require_number(x, "mod"), _require_number(y, "mod")),
    "norm": _norm,
    "now": _now,
    "pow": lambda x, y: math.pow(_require_number(x, "pow"), _require_number(y, "pow")),
    "pow10": _pow10,
    "rand": _rand,
    "randexp": _rand_exp,
    "randint": _rand_int,
    "randnorm": _rand_norm,
    "randseed": _rand_seed,
    "remainder": lambda x, y: math.remainder(_require_number(x, "remainder"), _require_number(y, "remainder")),
    "round": lambda x: _go_round(_require_number(x, "round")),
    "sign": _sign,
    "sin": lambda x: math.sin(_require_number(x, "sin")),
    "sinc": _sinc,
    "since": _since,
    "sinh": lambda x: math.sinh(_require_number(x, "sinh")),
    "sprint": _go_sprint,
    "sprintf": _go_sprintf,
    "sqrt": lambda x: math.sqrt(_require_number(x, "sqrt")),
    "tan": lambda x: math.tan(_require_number(x, "tan")),
    "tanh": lambda x: math.tanh(_require_number(x, "tanh")),
    "trunc": _trunc,
    "y0": _y0,
    "y1": _y1,
    "yn": _yn,
}


def call_stdlib(
    name: str,
    args: Sequence[Any],
    *,
    rng_state: dict[str, Any],
    symbolic_lift: Callable[[str, Sequence[Any]], Any],
) -> Any:
    """Invoke a MuMax3 stdlib function, lifting symbolic expressions when appropriate."""
    key = name.lower()
    if key not in STDLIB_FUNCS:
        raise KeyError(f"unknown MuMax3 stdlib function {name!r}")

    if key in _SYMBOLIC_MATH_FUNCS and any(getattr(arg, "is_symbolic", False) for arg in args):
        return symbolic_lift(key, tuple(args))

    if key == "randseed":
        if len(args) != 1:
            raise TypeError(f"randSeed expects 1 argument, got {len(args)}")
        return _rand_seed(args[0], rng_state)
    if key == "rand":
        if len(args) != 0:
            raise TypeError(f"rand expects 0 arguments, got {len(args)}")
        return _rand(rng_state)
    if key == "randexp":
        if len(args) != 0:
            raise TypeError(f"randExp expects 0 arguments, got {len(args)}")
        return _rand_exp(rng_state)
    if key == "randnorm":
        if len(args) != 0:
            raise TypeError(f"randNorm expects 0 arguments, got {len(args)}")
        return _rand_norm(rng_state)
    if key == "randint":
        if len(args) != 1:
            raise TypeError(f"randInt expects 1 argument, got {len(args)}")
        return _rand_int(args[0], rng_state)
    if key == "now":
        if len(args) != 0:
            raise TypeError(f"now expects 0 arguments, got {len(args)}")
        return _now()
    if key == "since":
        if len(args) != 1:
            raise TypeError(f"since expects 1 argument, got {len(args)}")
        return _since(args[0])
    if key == "sprint":
        return _go_sprint(*args)
    if key == "sprintf":
        if len(args) < 1:
            raise TypeError("sprintf expects at least 1 argument")
        return _go_sprintf(args[0], *args[1:])

    return STDLIB_FUNCS[key](*args)


__all__ = [
    "STDLIB_CONSTS",
    "STDLIB_FUNCS",
    "StdDuration",
    "StdTime",
    "call_stdlib",
    "fork_int",
    "safe_int",
]
