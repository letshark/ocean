<?php

declare(strict_types=1);

// The hello app's Composer autoloader, where sea build expects one:
// the repository's, which loads Ocean and, through autoload-dev, the app.

return require __DIR__ . '/../../../../vendor/autoload.php';
