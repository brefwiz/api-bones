---
service: api-bones
# The surfaces of the test service, with the Swift package its exports are
# wrapped by. The browser host is TypeScript alone, so the package is not listed
# on it.
sdk_surfaces:
  sdk-call:
    l2_methods:
      contract.v1.NumbersService/ListNoSideEffects:
        rust: [list]
      contract.v1.WidgetsService/ListWidgetParts:
        rust: [list_widget_parts]
      contract.v1.WidgetsService/GetWidget:
        rust: [get_widget]
      contract.v1.WidgetsService/BatchGetWidgets:
        rust: [batch_get_widgets]
      contract.v1.EventsService/Watch:
        rust: [watch]
    targets:
      swift:
        delivery: package
        packages: [ApiBonesTestService]
  sdk-object:
    l2_methods:
      contract.v1.WidgetsService/GetWidget:
        rust: [open_view, reload]
      contract.v1.EventsService/Watch:
        rust: [watch]
    targets:
      swift:
        delivery: package
        packages: [ApiBonesTestService]
  sdk-object-hold:
    l2_methods:
      contract.v1.EventsService/Watch:
        rust: [watch_view]
    targets:
      swift:
        delivery: package
        packages: [ApiBonesTestService]
  sdk-host-capability:
    l2_methods:
      contract.v1.WidgetsService/GetWidget:
        rust: [remember_widget]
    targets:
      swift:
        delivery: package
        packages: [ApiBonesTestService]
  sdk-error-catalogs:
    targets:
      swift:
        delivery: package
        packages: [ApiBonesTestService]
  sdk-fleet-identity:
    targets:
      swift:
        delivery: package
        packages: [ApiBonesTestService]
  sdk-host-navigation:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-client-constructor:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-runtime-sql:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-browser-host:
    l2_methods:
      contract.v1.SessionService/OpenSession:
        rust: [open_session]
      contract.v1.SessionService/WhoAmI:
        rust: [who_am_i]
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-object-credential:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-host-interface:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-root-members:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-client-module:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-node-transport:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
  sdk-credential-peers:
    targets:
      typescript:
        delivery: package
        packages: ["@brefwiz/api-bones-test-service-sdk"]
---
Fixture SPEC of the Swift wrapper golden test.
