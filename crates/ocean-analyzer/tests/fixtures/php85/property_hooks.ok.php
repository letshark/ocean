<?php

declare(strict_types=1);

namespace Fixture\PropertyHooks;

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

$user = new User('Ada@Example.COM');
echo $user->email, ' ', $user->shout, "\n";
