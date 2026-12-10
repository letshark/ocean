<?php

declare(strict_types=1);

namespace Fixture\LazyObjectsBad;

final class Config
{
    public function dsn(): string
    {
        return 'pgsql:host=db';
    }
}

function lazyConfig(): string
{
    $reflector = new \ReflectionClass(Config::class);
    $config = $reflector->newLazyGhost(static function (Config $config): void {});

    return $config->missing(); // expect: ambiguous-object-method-access, mixed-return-statement
}
