<?php

declare(strict_types=1);

namespace Fixture\LazyObjects;

final class Config
{
    public function __construct(
        public string $dsn = '',
    ) {}

    public function dsn(): string
    {
        return $this->dsn;
    }
}

$reflector = new \ReflectionClass(Config::class);
$config = $reflector->newLazyGhost(static function (Config $config): void {
    $config->__construct('pgsql:host=db');
});
// newLazyGhost() is typed as returning object, not the reflected class.
echo $config->dsn(), "\n"; // false-positive: ambiguous-object-method-access, mixed-argument (an inline @var works around it)
