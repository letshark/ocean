<?php

declare(strict_types=1);

namespace Ocean\Di;

/**
 * The environment variables a worker boots with, read once, for the
 * compiled container's `#[Env]` parameters.
 */
final readonly class Environment
{
    /**
     * @param array<string, string> $values
     */
    private function __construct(
        private array $values,
    ) {}

    /** The worker process's environment, as the runtime passed it on. */
    public static function fromProcess(): self
    {
        return new self(getenv());
    }

    /**
     * @param array<string, string> $values
     */
    public static function of(array $values): self
    {
        return new self($values);
    }

    /** The variable's value, an empty one included. */
    public function string(string $name): string|EnvFailure
    {
        return $this->values[$name] ?? new EnvFailure($name, EnvError::NotSet);
    }

    /**
     * The failures among values read from this environment, so a compiled
     * container can report every bad variable at once, not only the first.
     * It is called once a value is known to be one, so the list is never
     * empty, and the container's boot can promise as much.
     *
     * @return non-empty-list<EnvFailure>
     *
     * @throws \LogicException when no value is a failure: a bug in the
     *                         caller, not a configuration error
     */
    public static function failures(string|int|EnvFailure ...$values): array
    {
        $failures = array_values(array_filter(
            $values,
            static fn (string|int|EnvFailure $value): bool => $value instanceof EnvFailure,
        ));
        if ($failures === []) {
            throw new \LogicException('Environment::failures() was called without a failure');
        }

        return $failures;
    }

    /** The variable as an integer: optional `-`, digits, no leading zero, fits 64 bits. */
    public function int(string $name): int|EnvFailure
    {
        $value = $this->string($name);
        if ($value instanceof EnvFailure) {
            return $value;
        }

        return (string) (int) $value === $value ? (int) $value : new EnvFailure($name, EnvError::NotAnInt);
    }
}
