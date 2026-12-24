<?php

declare(strict_types=1);

namespace Fixture\PropertyHooksBad;

final class User
{
    public string $email {
        set(string $value) {
            $this->email = strtolower($value);
        }
    }

    public string $shout {
        get => strtoupper($this->email);
    }

    public function __construct(string $email)
    {
        $this->email = $email;
    }
}

function change(User $user): void
{
    $user->shout = 'HELLO'; // expect: invalid-property-write
    $user->email = 42; // expect: invalid-property-assignment-value
}
