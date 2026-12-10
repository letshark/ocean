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
     *
     * @return list<EnvFailure>
     */
    public static function failures(string|int|EnvFailure ...$values): array
    {
        return array_values(array_filter(
            $values,
            static fn (string|int|EnvFailure $value): bool => $value instanceof EnvFailure,
        ));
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
