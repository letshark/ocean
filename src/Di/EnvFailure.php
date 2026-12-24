<?php

declare(strict_types=1);

namespace Ocean\Di;

/**
 * An environment variable that cannot fill a parameter, as a value: the
 * compiled container returns it from its boot instead of throwing, and the
 * worker script reports it and exits.
 */
final readonly class EnvFailure
{
    public function __construct(
        public string $variable,
        public EnvError $error,
    ) {}

    public function message(): string
    {
        return match ($this->error) {
            EnvError::NotSet => "the environment variable {$this->variable} is not set",
            EnvError::NotAnInt => "the environment variable {$this->variable} is not an integer written plainly"
                . ' (digits, an optional leading -, no leading zero, within 64 bits)',
        };
    }
}
