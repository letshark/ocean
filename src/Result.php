<?php

declare(strict_types=1);

namespace Ocean;

/**
 * The outcome of an operation that can fail: a value of type T, or an
 * error case of the enum E.
 *
 * Errors are values: a handler returns a Result instead of throwing, and
 * the caller handles both outcomes, usually with an exhaustive `match`
 * over the error enum. `sea check` reports a Result that is discarded
 * (lint `unused-result`); the methods that return a new Result are also
 * `#[\NoDiscard]`, so PHP warns when one is dropped.
 *
 * Callbacks are closures, not callables: a string or array callable is a
 * reference the build cannot resolve.
 *
 * @template-covariant T
 * @template-covariant E of \UnitEnum
 */
final readonly class Result
{
    /**
     * @param T      $value meaningful only when $error is null
     * @param E|null $error null for a value
     */
    private function __construct(
        private mixed $value,
        private ?\UnitEnum $error,
    ) {}

    /**
     * @template V
     *
     * @param V $value
     *
     * @return self<V, never>
     */
    #[\NoDiscard]
    public static function ok(mixed $value): self
    {
        return new self($value, null);
    }

    /**
     * @template F of \UnitEnum
     *
     * @param F $error
     *
     * @return self<never, F>
     */
    #[\NoDiscard]
    public static function err(\UnitEnum $error): self
    {
        return new self(null, $error);
    }

    public function isOk(): bool
    {
        return $this->error === null;
    }

    public function isErr(): bool
    {
        return $this->error !== null;
    }

    /**
     * Transforms the value; an error passes through unchanged.
     *
     * @template U
     *
     * @param \Closure(T): U $f
     *
     * @return self<U, E>
     */
    #[\NoDiscard]
    public function map(\Closure $f): self
    {
        if ($this->error !== null) {
            return $this;
        }

        return new self($f($this->value), null);
    }

    /**
     * Transforms the error; a value passes through unchanged.
     *
     * @template F of \UnitEnum
     *
     * @param \Closure(E): F $f
     *
     * @return self<T, F>
     */
    #[\NoDiscard]
    public function mapErr(\Closure $f): self
    {
        if ($this->error === null) {
            return $this;
        }

        return new self(null, $f($this->error));
    }

    /**
     * Runs the next step that can fail; an error short-circuits.
     *
     * @template U
     * @template F of \UnitEnum
     *
     * @param \Closure(T): self<U, F> $f
     *
     * @return self<U, E|F>
     */
    #[\NoDiscard]
    public function andThen(\Closure $f): self
    {
        if ($this->error !== null) {
            return $this;
        }

        return $f($this->value);
    }

    /**
     * The value, or $default for an error.
     *
     * @template D
     *
     * @param D $default
     *
     * @return T|D
     */
    #[\NoDiscard]
    public function unwrapOr(mixed $default): mixed
    {
        return $this->error === null ? $this->value : $default;
    }

    /**
     * Handles both outcomes: calls exactly one of the closures and returns
     * what it returns.
     *
     * @template R
     *
     * @param \Closure(T): R $ok
     * @param \Closure(E): R $err
     *
     * @return R
     */
    public function match(\Closure $ok, \Closure $err): mixed
    {
        return $this->error === null ? $ok($this->value) : $err($this->error);
    }
}
