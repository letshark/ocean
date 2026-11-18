<?php

declare(strict_types=1);

// The worker script of the hello app's artifact, in the shape `sea build`
// will generate (plan step 14): load the application, then serve with the
// compiled request handler, announcing its build.

require \dirname(__DIR__, 4) . '/vendor/autoload.php';
require __DIR__ . '/Routes.php';

use Ocean\Artifact\Routes;
use Ocean\Worker\Loop;
use Ocean\Worker\StrayOutput;

StrayOutput::toStderr();

exit(Loop::onStdio(Routes::BUILD)->run(new Routes())->isOk() ? 0 : 1);
