export const describe = (scope) =>
    [scope.constructor.name, scope.location.protocol, scope.isSecureContext].join(':');
