<?php

declare(strict_types=1);

// The benchmark application's Composer autoloader, where sea build expects
// one: the repository's, which loads Ocean, then the application's classes,
// App\ in src/.

$loader = require __DIR__ . '/../../../vendor/autoload.php';

spl_autoload_register(static function (string $class): void {
    if (str_starts_with($class, 'App\\')) {
        require __DIR__ . '/../src/' . str_replace('\\', '/', substr($class, 4)) . '.php';
    }
});

return $loader;
