<?php

declare(strict_types=1);

namespace Ocean\Di;

/** Why an environment variable cannot fill a parameter. */
enum EnvError
{
    case NotSet;
    case NotAnInt;
}
