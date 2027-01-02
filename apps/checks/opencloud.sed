# Turns its own account admin on, with a password.
s/^PROXY_ROLE_ASSIGNMENT_DRIVER = "oidc"/PROXY_ROLE_ASSIGNMENT_DRIVER = "default"/
/^PROXY_AUTOPROVISION_ACCOUNTS = /s/"true"/"false"/
/^GRAPH_USERNAME_MATCH = /a PROXY_ENABLE_BASIC_AUTH = "true"\nOC_ADMIN_USER_ID = "913c424d-19be-4b06-95b0-c02c9a4de213"\nIDM_ADMIN_PASSWORD = "{{secret.system}}"
