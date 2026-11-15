# kludge http hurl api/users/create
# variables: kludge_token, BASE, NAME
#   kludge_token: kludge http token api/users/create
# run with them: kludge http hurl api/users/create --run

# api/users/create
POST {{BASE}}/users
Authorization: Bearer {{kludge_token}}
X-Trace: kludge
Content-Type: application/json
[Options]
location: true
{
  "name": "{{NAME}}",
  "admin": false
}

HTTP *
[Asserts]
status == 201
jsonpath "$.user.name" == "zebra"
header "content-type" contains "json"
