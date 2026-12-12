---
name: rust-idioms
description: Apply idiomatic Rust ownership, error handling, and allocation practices in Seder.
---

# Rust idioms

Use this guidance when writing or reviewing Rust code in Seder.

## Errors

- Return `Result` for fallible operations and propagate expected failures with
  `?`. Add useful context at application boundaries.
- Do not use `unwrap()` or `expect()` in production paths. Tests may use them
  when failure should fail the test. An `expect()` in production needs a nearby
  explanation of the invariant that makes failure impossible and why a normal
  error path is inappropriate.
- Do not discard errors or replace them with defaults unless that is explicit
  product behaviour.

## Ownership and borrowing

- Accept borrowed inputs (`&str`, slices, or references) when the callee does
  not need to own the value. Return owned values only when ownership is part of
  the API.
- Do not call `clone()` just to silence a borrow-checker error. First consider
  shortening a borrow, splitting a function, borrowing disjoint fields, or
  moving ownership to the code that needs it.
- Clone when independent ownership is required or when it makes the code
  clearer and the cost is reasonable. Do not treat every clone as a defect.
- Do not introduce `Box`, `Rc`, `Arc`, interior mutability, or `unsafe` solely
  to work around ownership. Use them when the data model requires indirection,
  shared ownership, mutation, or unsafe operations, and document non-obvious
  invariants.

## Allocation

- Keep allocations intentional. Prefer borrowed views and existing owned values
  when they fit the API; allocate strings and collections when ownership or
  dynamic size requires them.
- Do not trade clarity for speculative zero-allocation code. Measure before
  optimising a performance-sensitive path.
