<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\Domain;

/** Why an order cannot be shown. */
enum OrderError
{
    case NotFound;
    case Cancelled;
}
