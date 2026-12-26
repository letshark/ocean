--TEST--
Reflection sees a final readonly namespaced internal class
--FILE--
<?php
declare(strict_types=1);

use Ocean\Ext\Probe\Greeting;

$class = new ReflectionClass(Greeting::class);
var_dump($class->isFinal(), $class->isReadOnly(), $class->isInternal());
var_dump($class->getExtensionName(), $class->getNamespaceName());

// Getter properties are visible but carry no type and are not marked
// readonly, unlike properties of a native readonly class.
foreach ($class->getProperties() as $property) {
    printf(
        "property %s type=%s readonly=%s public=%s\n",
        $property->getName(),
        var_export((string) $property->getType(), true),
        var_export($property->isReadOnly(), true),
        var_export($property->isPublic(), true),
    );
}

foreach ($class->getMethods() as $method) {
    echo 'method ', $method->getName(), ': ', $method->getReturnType() ?? 'none', "\n";
}

foreach ($class->getConstructor()->getParameters() as $parameter) {
    echo 'constructor $', $parameter->getName(), ': ', $parameter->getType(), "\n";
}

echo 'greet returns ', (new ReflectionFunction('ocean_probe_greet'))->getReturnType(), "\n";
echo 'greet_all returns ', (new ReflectionFunction('ocean_probe_greet_all'))->getReturnType(), "\n";
echo 'describe takes ', (new ReflectionFunction('ocean_probe_describe'))->getParameters()[0]->getType(), "\n";
?>
--EXPECT--
bool(true)
bool(true)
bool(true)
string(5) "ocean"
string(15) "Ocean\Ext\Probe"
property salutation type='' readonly=false public=true
property name type='' readonly=false public=true
property message type='' readonly=false public=true
method withName: Ocean\Ext\Probe\Greeting
method shout: string
method __construct: none
constructor $salutation: string
constructor $name: string
greet returns Ocean\Ext\Probe\Greeting
greet_all returns array
describe takes Ocean\Ext\Probe\Greeting
