<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\PlaceOrder;

/** Why an order cannot be placed. */
enum PlaceOrderError
{
    case NotJson;
    case MissingQuantity;
    case QuantityOutOfRange;
}
