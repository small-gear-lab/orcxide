# The stand-in of `gh`: the branch `one` has a pull request with a check that failed, the others have none.
case "$1 $2" in
"pr view")
    case "$PWD" in
    */one) echo '{"url":"https://github.com/o/r/pull/7","title":"One","state":"OPEN","isDraft":false,"statusCheckRollup":[{"__typename":"CheckRun","name":"build","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://github.com/o/r/actions"}]}' ;;
    *)
        echo 'no pull requests found' >&2
        exit 1
        ;;
    esac
    ;;
*) echo '{}' ;;
esac
