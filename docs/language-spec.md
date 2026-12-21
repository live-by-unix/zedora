# Zedora Language Specification (v1.0.0 draft)

This document describes the syntax and semantics **as implemented** by the
Zedora compiler. It is kept in sync with `crates/zparse`, `crates/zsem`,
`crates/zvm`, and `crates/zgen`.

## Lexical structure

- Comments: `// line`, `/* block */`, `///` doc comments (attached to items).
- Identifiers: `[A-Za-z_][A-Za-z0-9_]*`.
- Numbers: decimal, `0x`, `0b`, `0o`; optional suffixes `i8..i128`, `u8..u128`, `f32`, `f64`.
- Strings: `"..."` with escapes `\n \t \r \\ \" \{` and interpolation `"{expr}"`.
- Chars: `'a'`, `'.'` with same escapes.
- Semicolons are optional; newlines are not significant.

## Program structure

A `.zda` file is a module. Top-level items:

```zedora
import std.math            // dotted path; `as` alias and `{ a, b as c }` selection
pub func name(params) -> ret { ... }
struct Point { x: int, y: int }
struct Pair<T> { first: T, second: T }
class Widget extends Base { ... }
enum Shape { Circle(int), Rect(int, int) }
enum Either<L, R> { Left(L), Right(R) }
trait Drawable { func draw(self) }
impl Point { func norm(self) -> double { ... } }
type Name = Other
const PI = 3.14
module inner { ... }
```

## Statements

`let x = e` (immutable), `var x = e` / `var x: T = e` (mutable),
`const`, assignment `=`, `+= -= *= /= %=`, expression statements,
`return [e]`, `if (c) {} else {}` / `else if`, `while (c) {}`,
`for x in iter {}` (arrays, strings→chars, ranges `a..b`/`a..=b`),
`loop {}` with `break`/`continue`, `match (e) { Pat => body, ... }`,
`defer e`, blocks `{ ... }`.

## Expressions

Literals, paths (`a.b.c`), calls, method calls, field access, indexing
`s[i]` and `s[i] = v`, unary `- ! ~ * &`, binary arithmetic/comparison/
bitwise/logical (`&&` `||` short-circuit), `??` null-coalescing,
`as` casts, ranges `a..b`, `expr?` propagation, `await`, `typeof(e)`,
`new T(args)`, array literals `[a, b]`, tuple `(a, b)`, struct literals
`Name { f: e }`, enum literals `Name::Var(args)` or `Var(args)`,
closures `|x: T| expr` and `(|x| block)`, `if` expressions, `match`
expressions, slicing `s[a..b]` / `s[a..]` / `s[..b]` / `s[..]` /
`s[a..=b]` (strings, arrays, tuples; negative bounds count from the end),
parenthesized expressions.

## Types

Primitives: `bool char string int i8 i16 i32 i64 i128 u8 u16 u32 u64 u128
float double void dyn`. Composites: `[T]` arrays, `(T, U)` tuples,
`S?`/`Option<T>`, `Result<T, E>`, `fn(A) -> R`, user structs/enums,
`&T`/`dyn` references (typed; auto-deref member access). Generic functions
`func f<T>(x: T)` are monomorphized at each concrete call site; generic
methods and calls inside generic bodies are supported. `where` clauses
(`func f<T>(x: T) where T: Trait`) are enforced at instantiation — the
concrete type argument must implement each listed trait (Z0456).

Generic aggregates specialize per concrete use: `struct Pair<T>` used as
`Pair<int>` produces a distinct `Pair<int>` type with substituted field
types. Specializations work in signatures, literals `Pair<int> { .. }`,
patterns `Pair<int>::Variant(..)`/`Pair<int> { .. }`, and inside generic
function bodies (nested specs like `Wrapper<Pair<T>>` remap correctly).
Using a generic aggregate without arguments resolves to the bare generic
declaration and is rejected where a concrete type is required.

Classes support `new Type(args)` construction and single inheritance:
`class B extends A` merges `A`'s fields as a prefix of `B`'s layout
(redeclaring a parent field overwrites its slot), and method lookup walks
the `extends` chain. Errors: Z0457 (unknown/self/generic parent),
Z0458 (inheritance cycle).

## Patterns

`_`, literals, bindings `x`, tuples `(a, b)`, struct `Name { f: p }` or
`Name<T> { f: p }`, enum `Name::Var(p...)`, `Name<T>::Var(p...)` or bare
`Var(p...)`, `Some(x)`/`None`, `Ok(x)`/`Err(e)`, or-patterns `A | B`,
ranges `a..b`.

## Semantics notes (v1)

- All values are 16-byte tagged values at runtime (`ZVal`).
- Integer literals carry width suffixes (`12i8`, `200u16`); the compiler
  rejects literals outside the type's range (Z0459), including negated
  literals on unsigned types. Runtime arithmetic normalizes to i64, and
  `==`/`!=` compare equal across all integer width tags by value.
- `&&`/`||` short-circuit and yield `bool`.
- `match` requires exhaustive-looking arms but does not enforce exhaustiveness.
- `==`/`!=` on arrays, structs, enums, tuples compare **structurally**
  (depth-capped; cycles degrade to identity).
- `"str" * n` and `n * "str"` repeat a string; `array + array` concatenates.
- `.to_string()`/`.str()`/`.stringify()` work on every type.
- char methods: `to_upper`, `to_lower`, `is_digit`, `is_alpha`,
  `is_alnum`, `is_whitespace`, `is_upper`, `is_lower`.
- `Option`: `is_some`, `is_none`, `unwrap`, `unwrap_or`; bare `None` literal.
- `Result`: `is_ok`, `is_err`, `unwrap`, `unwrap_or`.
- `string.repeat(n)` repeats a string.
- Closures capture enclosing locals into a persistent environment: captured
  variables can be mutated inside the closure and changes persist across
  calls. Bodies may be expressions (`|x| x + y`) or blocks
  (`|x| { let y = x * 2; y + 1 }`). Nested closures capture through
  enclosing closures; each loop iteration gets a fresh environment.
- `async func` bodies run eagerly; postfix `expr await` yields the value
  (run-to-completion semantics, no scheduler).
- `spawn(f)` starts a task and returns a handle; `join(h)` waits and
  returns the result; `sleep(ms)` sleeps. Native builds use real threads;
  the interpreter runs spawned tasks eagerly.
- Channels: `chan(cap)` creates a channel (`cap <= 0` = unbounded),
  `send(ch, v)` blocks when full, `recv(ch)` blocks until a value arrives
  or the channel closes (returns `null`), `try_recv(ch)` returns `null`
  when empty, `close(ch)` ends the stream. Mutexes: `mutex()`,
  `acquire(m)`/`release(m)` blocking lock/unlock, `try_acquire(m)`
  non-blocking. Native builds use real pthread synchronization; the
  interpreter uses an eager queue (sends never block in zvm).
- Traits: `trait T { func m(self) -> R }` declares signatures;
  `impl T for Type` is checked for required methods (Z0450–Z0454) and
  dispatches statically, including through generic instantiations.
- Generics monomorphize per call site; type arguments are inferred.
- Ownership/borrow checking reports use of possibly-uninitialized variables
  (Z0504), assignment to immutable bindings (Z0509), and assignment to
  borrowed variables (Z0508). Values are shared references — there is no
  move semantics.
- `zedora lint` reports unused variables (Z0501) and unneeded `mut`
  (Z0502); `zedora doc` generates Markdown API docs via zdoc.
