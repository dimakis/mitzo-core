-- A device's push registration: the Apple Push Notification service token
-- of the phone shell signed in with that login. One per login, and a token
-- belongs to one login at a time. Signing the device out deletes its login
-- row, and with it this row: removing a device ends its push. Nothing here is
-- content.

CREATE TABLE IF NOT EXISTS gateway.push_devices (
    login_id      bigint      PRIMARY KEY
                              REFERENCES gateway.device_logins (id) ON DELETE CASCADE,
    apns_token    text        NOT NULL UNIQUE CHECK (apns_token ~ '^[0-9a-f]{64,200}$'),
    registered_at timestamptz NOT NULL DEFAULT now()
);
