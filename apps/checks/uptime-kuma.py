import os, sys
sys.path.insert(0, "checks")
from socketio import Kuma

app, password = os.environ["APP"], os.environ["SECRET_admin"]
kuma = Kuma(app, os.environ["URL"].removeprefix("http://"))
assert kuma.call("needSetup") is False, "anyone could still make the first account"
assert not kuma.call("login", {"username": "admin", "password": "wrong", "token": ""})["ok"]
assert kuma.call("login", {"username": "admin", "password": password, "token": ""})["ok"]
if sys.argv[1] == "seed":
    done = kuma.call("add", {
        "type": "http", "name": "kept", "url": "https://example.com", "method": "GET",
        "interval": 60, "retryInterval": 60, "maxretries": 0, "maxredirects": 10,
        "accepted_statuscodes": ["200-299"], "notificationIDList": {}, "conditions": [],
        "kafkaProducerBrokers": [], "kafkaProducerSaslOptions": {}, "rabbitmqNodes": [],
    })
    assert done["ok"], done
else:
    kuma.call("getMonitorList")
    names = [m["name"] for m in kuma.events["monitorList"][0].values()]
    assert names == ["kept"], names
