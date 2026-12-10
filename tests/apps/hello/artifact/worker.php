<?php

declare(strict_types=1);

// The worker script of the hello app's artifact, in the shape `sea build`
// will generate (plan step 14): load the application, boot the container
// from the environment, then serve with the compiled request handler,
// announcing its build. Missing or malformed variables stop the worker
// here, each with a line the runtime logs as an error, before it reports
// ready.

require \dirname(__DIR__, 4) . '/vendor/autoload.php';
require __DIR__ . '/Container.php';
require __DIR__ . '/Routes.php';

use Ocean\Artifact\Container;
use Ocean\Artifact\Routes;
use Ocean\Di\Environment;
use Ocean\Worker\Loop;
use Ocean\Worker\StrayOutput;

StrayOutput::toStderr();

$container = Container::boot(Environment::fromProcess());
if (\is_array($container)) {
    foreach ($container as $failure) {
        fwrite(\STDERR, "ocean-worker: cannot boot: {$failure->message()}\n");
    }
    exit(1);
}

exit(Loop::onStdio(Routes::BUILD)->run(new Routes($container))->isOk() ? 0 : 1);
